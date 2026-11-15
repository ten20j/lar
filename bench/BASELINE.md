# Lar Phase 0 baseline

*Measured 2026-11-07 on Jim's Mac mini (M1, 8 GB, macOS 26.1) with nothing else building. The HAOS VM was running alongside, as it does in normal use. Raw results are in [`results/baseline/`](results/baseline/).*

**Build:** Rust 1.99.1, `release` profile (`opt-level = "z"`, fat LTO, `codegen-units = 1`, stripped, `panic = "unwind"`), target `aarch64-apple-darwin`, default features `ntfy` + `store-sqlite`. The bundled SQLite is trimmed with `LIBSQLITE3_FLAGS` (see `.cargo/config.toml`).

**Workload:** `dev/config`, with the ntfy plugin connected to the real ntfy.sh over TLS (stream open, keepalives every ~45 s), one daily automation (the 00:00 tick), the REST API on localhost, and the SQLite store.

## Against the main plan's §3 budget

| Metric | Measured | §3 target | Verdict |
|---|---|---|---|
| Binary size, stripped | **4.37 MB** | ≤ 15 MB | Well under (Phase 0's plugin set only) |
| Idle memory (RSS p50, 10 min) | **10.0 MB** (max 10.3 MB) | ≤ 20 MB | Under |
| Physical footprint (macOS) | **3.7 MB** | n/a | |
| Idle CPU | **0.000 %** of one core | < 0.5 % | Under |
| Threads | 3 | n/a | |
| Startup to READY (p50 / p95, 20 runs) | **2 ms / 5 ms** (6 ms wall) | < 1 s | Far under |
| Graceful shutdown | 18 ms | n/a | |
| 6 h soak (RSS p50 / max / last) | **6.7 / 10.1 / 6.7 MB**, CPU 0.001 %, 3 threads | RSS flat over the run | Pass (see below) |

## Linux

**x86_64, measured in CI** (GitHub `ubuntu-latest` runner, [run 42475307009](https://github.com/ten20j/lar/actions/runs/42475307009), 2026-11-08). The workload is `dev/ci-config` against the local plain-HTTP `mock-ntfy`, so there's no TLS. This is the first time Lar has run on Linux.

| Metric | Measured |
|---|---|
| Binary size, stripped (glibc, default features) | 5.71 MB |
| Idle RSS (60 s, p50) | 7.66 MB (PSS 5.69 MB) |
| Idle CPU | 0.000 % |
| Threads | 2 |
| Wakeups (context switches) | 1.0 per min |
| Startup to READY (p50 / p95, 20 runs) | 5 ms / 5 ms |
| Graceful shutdown | 6 ms |

**Cross-built sizes from the same run** (`opt-level = "z"`, `webpki-roots`), checked but not run, since there's no ARM Linux host or Pi:

| Target | Size |
|---|---|
| aarch64, static musl (recommended for the Pi) | 5.08 MB |
| aarch64, glibc 2.36 | 5.20 MB |
| armv7, glibc 2.36 | 4.86 MB |
| x86_64, static musl | 5.76 MB |

## Decisions Phase 0 made

| Question | Answer | Evidence |
|---|---|---|
| Q2 opt-level | `z` | [X1](findings/X1-opt-level.md): −21 % size on macOS, −8.5 % on aarch64 Linux; TLS handshake +10 %, startup unchanged |
| Q3 store | SQLite | [X2](findings/X2-store.md): redb saves 0.5 MB binary and 0.05 MB RSS (under the 1 MB bar); both survive 100 crash kills |
| Q4 HTTP/TLS | reqwest 0.13 with `rustls-no-provider` + ring; platform verifier on macOS, `webpki-roots` on Linux | Card T; the platform verifier fails without a CA bundle |
| Q5 Linux build | static musl, system allocator | [X3](findings/X3-linux-build.md), size only |
| What's big | SQLite (trimmed, −327 KB), std, minijinja, serde-saphyr, rustls | [X4](findings/X4-bloat.md) |
| Q6 plugin trait | adds `run`, routes actions by `domain.name`, passes config unparsed | Phase 0 plan §5.4; cards A2 and D |
| Q7 scheduler | DST-safe, re-reads the wall clock at least every 5 min, 30 min catch-up in-process | Cards B1 and B2 |
| Q8 YAML | serde-saphyr handles tagged triggers and line numbers; `!secret` is a text pre-pass with redaction | Card C |
| Q9 panic isolation | works: a panicking plugin is restarted with backoff | Card A2 |

## Notes and caveats

- **TLS adds most of the early idle memory.** The same binary idled at about 5 MB RSS against a local plain-HTTP mock (X2), versus 10 MB in the first 10 minutes with a live TLS stream to ntfy.sh. Over the 6 h soak it settled at 6.7 MB, so much of that gap is startup and handshake memory that macOS later reclaims.
- **Wakeups on macOS are unreliable:** 0 per min in the 10-minute run, 623.8 per min over the 6 h soak. The sampler, not `lar`, is the likely problem.
- **Still owed:** a run on ARM Linux, the Pi Zero 2 W claim, and power-loss durability (the crash test kills the process, not the power).

## 6 h soak

*Ran 2026-11-07 20:52 PST to 2026-11-08 02:53 PST (21,600 s), sampled every 5 min after a 60 s warm-up, on the same build and `dev/config` as above. Raw result: [`results/baseline/20261108T105308Z-…-idle.json`](results/baseline/20261108T105308Z-jimMini-aarch64-apple-darwin-release-idle.json).*

| Metric | Result |
|---|---|
| RSS p50 / max / last | 6.72 MB / 10.13 MB / 6.72 MB |
| Physical footprint (p50) | 3.69 MB |
| CPU | 0.001 % of one core |
| Threads | 3 (max) |
| Wakeups (macOS sampler) | 623.8 per min, average |
| Shutdown after SIGTERM | 28 ms |

**Pass criteria (Phase 0 plan §11, scaled to 6 h):**

- **RSS flat, no upward trend: pass.** RSS finished at its median (6.72 MB), a third below the 10.1 MB peak, so memory went down over the run, not up. The peak matches the 10-minute run's early number, and macOS later reclaimed pages. *Caveat:* `xtask idle` keeps only the summary, not every sample, so the exact "RSS at 1 h" figure and the per-sample CSV §11 asks for aren't available. Recording the samples is a small xtask change for Phase 1.
- **Midnight tick fired once at 00:00:00 ± 1 s: pass.** ntfy.sh's history for the topic holds exactly one message after the soak began: id `AApn19RU6btr`, server time 2026-11-08T08:00:00Z, text "Midnight tick at 2026-11-08T00:00:00-08:00". Lar's own stream received it back 0.32 s later (`sensor.ntfy_last_message` in `dev/config/lar.db`, `last_changed` 08:00:00.3247Z). So both the publish and the subscription were alive at midnight. **It did not reach Jim's phone:** no notification arrived. Lar did its part, because ntfy.sh stored the message, so the gap is between ntfy.sh and the phone. The most likely cause is that the phone was never subscribed to the soak's randomly generated topic.
- **No unexpected plugin restarts: not proven, nothing suggests one.** The soak discarded `lar`'s stderr, so there's no log to check. The process never exited, and the ntfy stream was demonstrably connected at midnight.
- **Network-outage reconnect:** not tested (that step was Pi-only).

**New observation:** the macOS sampler reported 623.8 wakeups per min over 6 h, against 0 in the 10-minute run. The two numbers can't both be right. The sampler's macOS wakeup reading is unreliable, so treat wakeups as unmeasured until a Linux run counts context switches.

# Phase 1

*Measured 2026-11-08 on Jim's Mac mini (M1, 8 GB, macOS 26.1), nothing else running, `release` profile as above. Raw results (JSON, the new per-sample CSV, `lar`'s stderr log, the bloat table) are in [`results/phase1/`](results/phase1/).*

**Workload:** `dev/ci-config` against local `mock-ntfy` and `mock-cloud` on loopback (plain HTTP, so **no TLS**), with all four plugins configured (ntfy, Home Connect, LG ThinQ, Pushover), the midnight tasks automation and scripts, the REST API, the web UI and the SQLite store. Home Connect stays signed out, as in CI. **Jim's real plugins, connected over TLS, are measured in wave 5**, so these numbers are a floor, not the final footprint.

| Metric | Phase 1 | Phase 0 | §3 target | Verdict |
|---|---|---|---|---|
| Binary size, stripped | **5.56 MB** (5,556,544 B) | 4.37 MB | ≤ 15 MB | Under (+1.18 MB, +27 %) |
| Idle RSS p50 / max / last (10 min) | **4.64 / 6.32 / 5.01 MB** | 10.0 / 10.3 MB | ≤ 20 MB | Under |
| Physical footprint | 3.41 MB | 3.7 MB | n/a | |
| Idle CPU | **0.003 %** of one core | 0.000 % | < 0.5 % | Under |
| Threads | 2 | 3 | n/a | |
| Wakeups (macOS sampler, fixed by card Q) | 0.0 per min | unreliable | n/a | See [Q-wakeups](findings/Q-wakeups.md) |
| Startup to READY p50 / p95 (20 runs) | **8 ms / 12 ms** (13.5 ms wall) | 2 / 5 ms | < 1 s | Far under |
| Graceful shutdown | 11 ms | 18 ms | n/a | |

`cargo xtask budgets` passes on all three result files (ceilings and the 3 % ratchet against the new `budgets.toml` baseline).

**Reading the RSS:** the drop from 10.0 to 4.6 MB is the workload, not an optimisation. Phase 0 had a live TLS stream to ntfy.sh, and the first minutes of TLS cost most of that memory (see Phase 0's notes). This run has none. The per-sample CSV (22 samples) shows RSS rising from 3.2 MB at t=0 to a 6.3 MB peak and settling around 4.6 MB, with no upward trend. Compare with Phase 0 only after wave 5 gives a like-for-like TLS number.

**Binary growth:** +1.18 MB for three plugins, the executor and templates, the API routes and the UI. The 15 biggest crates by `.text` against Phase 0 (KiB):

| Crate | Phase 1 | Phase 0 |
|---|---|---|
| [Unknown] | 746.4 | 672.3 |
| std | 514.7 | 423.3 |
| minijinja | 268.3 | 264.5 |
| lar_config | 253.6 | 155.6 |
| rustls | 201.4 | 202.1 |
| serde_saphyr | 165.5 | 169.2 |
| lar_automation | 136.6 | n/a (new) |
| reqwest | 109.4 | 106.0 |
| lar_api | 105.4 | 47.6 |
| lar_plugin_home_connect | 97.2 | n/a (new) |
| lar (binary) | 96.5 | 46.9 |
| ring | 89.1 | 88.3 |
| clap_builder | 81.6 | 80.7 |
| jiff | 77.4 | 69.2 |
| tokio | 68.1 | 45.4 |

axum (67.8) is also new. lar_config grew 63 % (the automation, script and condition parser).

**Linux:** the `footprint` CI job now starts `mock-cloud` too and measures the same workload; its first run will fill in the Phase 1 x86_64 numbers, and `budgets.toml`'s Linux baselines still hold Phase 0's until then.

## Phase 1, wave 5: the live config with the real Home Connect stream

*Measured 2026-11-08 09:32–09:42 PST on the same Mac mini, nothing else building, HAOS VM running. `cargo xtask idle --duration 10m --config "~/Library/Application Support/Lar"`, `release` profile, same 5.56 MB binary as above. Raw results: [`results/phase1/20261108T174244Z-…-idle.json`](results/phase1/20261108T174244Z-jimMini-aarch64-apple-darwin-release-idle.json), with its samples CSV (the stderr log stays local; `*.log` is gitignored).*

**Workload:** Jim's production config as it went live (Home Connect only, phase-1-plan.md §11.1; a copy is in `dev/live-config/`): `home_connect` signed in to the real cloud with its event stream open over TLS, `ntfy` publish-only (`subscribe: false`, so no second stream), the midnight automation and `run_dishwasher` script, the monitor, the REST API and web UI, and the SQLite store. The log shows the plugin up and the dishwasher found within 2 s of READY, and no reconnects during the run.

| Metric | Live config | Phase 1 mock workload (no TLS) | Phase 0 (ntfy stream over TLS) | §3 target | Verdict |
|---|---|---|---|---|---|
| Idle RSS p50 / max / last (10 min) | **8.47 / 11.26 / 8.01 MB** | 4.64 / 6.32 / 5.01 MB | 10.0 / 10.3 MB | ≤ 20 MB | Under, with 8.7 MB to spare at the peak |
| Physical footprint | 4.34 MB | 3.41 MB | 3.7 MB | n/a | |
| Idle CPU | **0.003 %** of one core | 0.003 % | 0.000 % | < 0.5 % | Under |
| Threads | 3 | 2 | 3 | n/a | |
| Wakeups (macOS sampler) | 0.0 per min | 0.0 per min | unreliable | n/a | |
| Graceful shutdown | 22 ms | 11 ms | 18 ms | n/a | |

**Reading it:** the 21 samples hold around 10–11 MB for the first 4 minutes (the TLS handshake and the first state fetch), then drop and settle between 7.2 and 8.8 MB, with no upward trend. That's the same shape as Phase 0's ntfy-over-TLS run, about 1.5 MB lower at the median, so one TLS stream plus Phase 1's extra code costs less than Phase 0's measurement did. The mock workload's 4.6 MB stays the floor without TLS.

**`budgets.toml` is unchanged.** Its baseline is the CI workload (`dev/ci-config` against the mocks), which a ratchet can rerun. This live number can't be rerun in CI, so it's recorded here only.

**As a service:** `lar service install` (launchd agent `dev.lar.hub`, binary copied to `~/.local/bin/lar`) came up healthy. After `kill -9`, launchd restarted it within a few seconds, and Home Connect was back and had found the dishwasher about 1 s later.

## Phase 2: the Dyson plugin and `lar-mqtt`

*Measured 2026-11-08 on the same Mac mini, `release` profile, default features, shared machine (other agents were building and measuring in turns, so the startup tail is noisy). Raw results: [`results/phase2/`](results/phase2/). The idle run used `dev/ci-config` (a copy with the API on 127.0.0.1:18124, because Jim's live service holds 8124) against local `mock-ntfy`, `mock-cloud` and a `mock-dyson` with two devices; both Dysons were connected for the whole run.*

| Metric | Phase 2 | Phase 1 | §3 target | Verdict |
|---|---|---|---|---|
| Binary size, stripped | **5.82 MB** (5,822,784 B) | 5.56 MB | ≤ 15 MB | Under (+266 KB, +4.8 %) |
| Idle RSS p50 / max / last (10 min) | **5.36 / 9.85 / 5.62 MB** | 4.64 / 6.32 / 5.01 MB | ≤ 20 MB | Under (+0.72 MB at p50) |
| Physical footprint | 3.82 MB | 3.41 MB | n/a | |
| Idle CPU | **0.007 %** of one core | 0.003 % | < 0.5 % | Under |
| Threads | 2 | 2 | n/a | |
| Wakeups | 0.0 per min | 0.0 per min | n/a | |
| Startup to READY p50 / p95 (20 runs) | **12 ms / 144 ms** | 8 ms / 12 ms | < 1 s | Far under; the p95 is one slow run on a busy machine |
| Graceful shutdown | 89 ms | 11 ms | n/a | |

The binary grew 4.8 %, above the ratchet's 3 %, so `budgets.toml`'s `aarch64-apple-darwin` baseline is updated in this PR (5,822,784 B and 5,357,568 B). The Linux baselines are unchanged until CI's footprint job (which now also starts `mock-dyson`) reports.

**Code size** (`cargo bloat --profile bloat --crates`, `.text`): `lar_plugin_dyson` 101.5 KiB (96.0 KiB in the size run) and `lar_mqtt` 24.3 KiB, about 126 KiB together, or 3.2 % of the 3.9 MiB `.text`. Most of the +266 KB binary growth is these two crates plus the Dyson entity, config and schema code.

**`rumqttc` comparison: not done.** The plan's scratch-crate build needs network access and a large build on a shared 8 GB machine, so it was skipped. For scale, D15 expected `rumqttc` to add `flume`, `log`, `fixedbitset` and `tokio-stream` on top of its own code; `lar-mqtt` costs 24 KiB and no new crates.

## Phase 2, wave 5: the live config with the real Dysons and Home Connect

*Measured 2026-11-08 18:21–18:32 PST on the same Mac mini, nothing else building, HAOS VM running, Lar's service stopped for the run. `cargo xtask idle --duration 10m --config "~/Library/Application Support/Lar"`, `release` profile, the 5.82 MB Phase 2 binary. Raw results: [`results/phase2/20261109T023258Z-…-idle.json`](results/phase2/20261109T023258Z-jimMini-aarch64-apple-darwin-release-idle.json), with its samples CSV.*

**Workload:** Jim's production config after the Dyson import: `dyson` holding MQTT connections to both real 455s (environment polls every 30 s), `home_connect` with its event stream open over TLS, `ntfy` publish-only, the midnight automation, the monitor, the API and web UI, and the SQLite store. Both Dysons connected and the dishwasher was found within 1 s of startup; no warnings or reconnects during the run. `wakeup.yaml` and `bedtime_heaters.yaml` were not loaded yet; they add no connections.

| Metric | Live, Phase 2 | Live, Phase 1 (Home Connect only) | §3 target | Verdict |
|---|---|---|---|---|
| Idle RSS p50 / max / last (10 min) | **7.09 / 14.73 / 7.09 MB** | 8.47 / 11.26 / 8.01 MB | ≤ 20 MB | Under, with 5.3 MB to spare at the peak |
| Physical footprint | 4.98 MB | 4.34 MB | n/a | |
| Idle CPU | **0.038 %** of one core | 0.003 % | < 0.5 % | Under |
| Threads | 3 | 3 | n/a | |
| Wakeups (macOS sampler) | 0.0 per min | 0.0 per min | n/a | |
| Graceful shutdown | 91 ms | 22 ms | n/a | |

The p50 is lower than Phase 1's live run, so the RSS is dominated by allocator and TLS buffers that come and go rather than by the Dyson plugin. The higher peak and CPU fit the two extra connections and their 30 s polls. The shutdown time includes sending MQTT DISCONNECT to both Dysons.


## Phase 3: history and statistics

*Measured 2026-11-08 evening on the same Mac mini, `release` profile, default features (history on), Lar's launchd service left running on 8124 (scratch config copies listen on 18124), nothing else building. **The Home Assistant VM was down**, which frees RAM and may affect comparability with the Phase 1 and 2 runs. Workload as in Phase 2: `dev/ci-config` against local `mock-ntfy`, `mock-cloud` and a two-device `mock-dyson`. Raw results and the soak output: [`results/phase3/`](results/phase3/).*

### Footprint

| Metric | Phase 3, history on | history off (same binary) | Phase 2 | §3 target | Verdict |
|---|---|---|---|---|---|
| Binary size, stripped | **6.19 MB** (6,188,864 B) | n/a | 5.82 MB | ≤ 15 MB | Under (+366 KB, +6.3 %) |
| Idle RSS p50 / max / last (10 min) | **5.996 / 8.880 / 5.767 MB** | 9.748 / 9.978 / 9.830 MB | 5.36 / 9.85 / 5.62 MB | ≤ 20 MB | Under |
| Physical footprint | **4.46 MB** | 3.82 MB | 3.82 MB | n/a | History adds 0.64 MB |
| Idle CPU | 0.008 % of one core | 0.005 % | 0.007 % | < 0.5 % | Under |
| Threads | 3 | 2 | 2 | n/a | History thread |
| Startup to READY p50 / p95 (20 runs) | 133 / 139 ms | 133 / 145 ms | 12 / 144 ms | < 1 s | Under; identical on and off |
| Graceful shutdown | 91 ms | 87 ms | 89 ms | n/a | |

**History's own cost.** The physical footprint says history adds **0.64 MB** (target: under 1 MB). The RSS p50s do not show it: the history-off run sat flat near 9.7 MB while the history-on run dropped from 8.9 to about 5.4 MB after 100 s and stayed there. That 4 MB step is allocator and page state that comes and goes between runs (compare the 5.4 to 9.9 MB spread already seen in Phase 2 and the Phase 1 live runs), larger than any effect of history, so the RSS pair cannot resolve a sub-megabyte difference. I did not repeat the pair. Startup READY is 133 ms on and off, so history does not delay it. The 12 ms Phase 2 p50 is not reproduced even with history off; Phase 2's p95 of 144 ms suggests the figure is bimodal on this machine (about 12 ms or about 135 ms), and wall time is the same as Phase 2's (223 ms).

**Code size** (`cargo bloat --profile bloat --crates`, `.text`, saved beside the size result): `lar_history` **116.8 KiB** of 4.1 MiB (2.8 %); SQLite's C code is counted under `[Unknown]` and was already linked for the store. The binary grew 366 KB: `lar_history`, history routes and the SVG renderer in `lar_api` (133.5 KiB, was 105 KiB at Phase 1), `lar_config` growth, and the larger `lar` binary crate (CLI `history`, `import history`).

`budgets.toml`'s `aarch64-apple-darwin` baseline is raised to 6,188,864 B and 5,996,544 B (binary +6.3 %, RSS +11.9 %, both over the 3 % ratchet), as a visible decision in this PR. `cargo xtask budgets` passes on the new size, idle (history on) and startup results. The Linux baselines are unchanged until CI's footprint job reports (it now measures history on, in a fresh copy of `dev/ci-config` for each step).

### Soak run (`cargo run --release -p lar-history --example soak`)

`SqliteHistory` driven directly with simulated time: a batch every 30 s, a pack at HH:01, a purge each simulated day, 7 days, values as one-decimal random walks (fixed seed), plus a 5-minute statistics row per series per window. **L0's measured Dyson change rates are not available** (Home Assistant is down, so there is no fixture), so the change share is a worst case: a change on every 30 s reading for the 200-series run, and for the Dysons' 8 series both every reading and one change in four. Mac mini, APFS.

| | 200 series, every reading | 8 series, every reading | 8 series, 1 in 4 |
|---|---|---|---|
| Readings written (7 days) | 4,032,000 | 161,280 | 40,326 |
| 5-minute stat rows | 403,200 | 16,128 | 16,128 |
| File after 7 days (WAL checkpointed) | 43.34 MB | 1.79 MB | 1.21 MB |
| Bytes per reading, whole file | 10.75 | 11.07 | 30.07 |
| Size per simulated day (day 1 to 7) | 6.12 MB | 241 KB | 169 KB |
| Largest WAL file | 10.9 MB | 4.2 MB | 4.3 MB |
| WAL growth per 30 s batch, mean / max | 8.3 / 14 pages (34 KB / 58 KB) | 2.2 / 7 pages (9 KB) | 2.1 / 5 pages (9 KB) |
| WAL growth per pack, mean / max | 1,414 / 1,699 pages (5.8 / 7.0 MB) | 57.5 / 82 pages (237 KB) | 45.6 / 63 pages (188 KB) |
| Append time per batch | 1.16 ms | 0.09 ms | 0.05 ms |

*WAL growth is the count of valid frames (4,120 B each) a call appended, read from the WAL file; the WAL is reused after each checkpoint and `journal_size_limit` truncates it to 4 MiB, so file length alone would undercount.*

**Against §2.3** (200 series, from the 7-day file). Packed raw blocks hold 4.0 B per reading (16.1 MB of payload for 4.01 M readings; 19.4 MB of pages, 4.8 B with page overhead), against the plan's ~3 B. The 5-minute rows are 53 B each (21.4 MB, the biggest table, but capped at 10 days of data, so it stops growing after day 10); hourly rows are 54 B each (1.8 MB, about 0.26 MB a day, about 95 MB a year, against the plan's ~70 MB). Once the 5-minute rows level off, 200 sensors changing on every reading grow by about 3.0 MB a day (2.8 MB raw plus 0.26 MB hourly), roughly 1.1 GB a year, about 1.8 times the plan's 600 MB raw estimate. Writes: a 30 s batch appends 8 pages, not the 2-3 estimated; a pack appends about 1,400 pages, not 600. That makes about 2,880 x 34 KB + 24 x 5.8 MB = 237 MB of WAL a day before checkpoints, about 3 times the plan's 80 MB figure and still far below the 2.3 GB a day of row-per-reading writes. The Dysons' 8 series cost 0.24 MB a day at worst (about 88 MB a year), 0.17 MB a day at one change in four, and about 9 KB of WAL per batch. The 1-in-4 file looks worse per reading (30 B) only because the 16,128 statistics rows, which don't depend on the change rate, are most of it. I have not investigated why batches and packs write more pages than estimated.

**Not measured:** the real Dyson change share (L0), and WAL behaviour on a Pi's SD card. A week of live growth will be on the status page.

## Phase 3, wave 5: the live config with history on

*Measured 2026-11-10 19:43–19:53 PST on the same Mac mini, nothing else building, **HAOS VM down** (it was running in Phase 2's live run), Lar's service stopped for the run. `cargo xtask idle --duration 10m --config "~/Library/Application Support/Lar"`, `release` profile, the deployed Phase 3 binary (with the wave 5 fixes). Raw results: [`results/phase3/20261111T035335Z-…-idle.json`](results/phase3/20261111T035335Z-jimMini-aarch64-apple-darwin-release-idle.json), with its samples CSV.*

**Workload:** Phase 2's live workload plus history (on by default, a 172 kB `history.db` with 29 series) **and the `lg_thinq` plugin**, which was added on 2026-11-10 (a washer and a dryer over the LG cloud). Both Dysons connected and the dishwasher was found within 1 s of READY.

| Metric | Live, Phase 3 | Live, Phase 2 | §3 target | Verdict |
|---|---|---|---|---|
| Idle RSS p50 / max / last (10 min) | **12.71 / 16.30 / 13.88 MB** | 7.09 / 14.73 / 7.09 MB | ≤ 20 MB | Under, with 3.7 MB to spare at the peak |
| Physical footprint | 5.82 MB | 4.98 MB | n/a | |
| Idle CPU | **0.038 %** of one core | 0.038 % | < 0.5 % | Under |
| Threads | 5 | 3 | n/a | One is the history thread |
| Wakeups (macOS sampler) | 2.9 per min | 0.0 per min | n/a | |
| Graceful shutdown | 90 ms | 91 ms | n/a | Includes the history flush |

**Not like for like.** The LG plugin and its cloud connections arrived between the two runs, so this run can't separate history's cost from LG's. History's own cost comes from E's on/off pair on the CI workload: +0.64 MB of physical footprint (section above). The physical footprint rose 0.84 MB in all, which leaves about 0.2 MB for LG. The p50 RSS rose more than the footprint, which fits allocator and TLS buffers, as in earlier phases. To pin it down, a history-off run of the live config would be needed, but it would need a second hub on Jim's real devices and cloud tokens. The peak is still inside §3.

## Phase 4: Deco presence

*Measured 2026-11-11 17:00–17:37 PST on the same Mac mini, `release` profile, default features (now with `deco`), HAOS VM down. Workload: Phase 3's (`dev/ci-config` against local `mock-ntfy`, `mock-cloud` and a two-device `mock-dyson`, history on) plus `mock-deco` from `dev/ci-config/mock-deco.json`, polled every 30 s, two people tracked. Raw results: [`results/phase4/`](results/phase4/).*

| Metric | Phase 4 | Phase 3 | §3 target | Verdict |
|---|---|---|---|---|
| Binary size, stripped | **6.47 MB** (6,471,776 B) | 6.19 MB | ≤ 15 MB | Under (+283 KB, +4.6 %) |
| Idle RSS p50 / max / last (10 min), quiet run | **9.55 / 13.16 / 9.55 MB** | 5.996 / 8.880 / 5.767 MB | ≤ 20 MB | Under |
| Idle RSS p50, first run (busy machine) | 10.96 MB | | | Not used for the baseline |
| Physical footprint | **4.34 MB** (first run 4.29 MB) | 4.46 MB | n/a | Flat |
| Idle CPU | 0.012 % of one core (first run 0.048 %) | 0.008 % | < 0.5 % | Under |
| Threads | 3 | 3 | n/a | |
| Startup to READY p50 / p95 (20 runs) | 10 / 19 ms | 133 / 139 ms | < 1 s | Under; the fast mode of the bimodal figure noted in Phase 3 |
| Graceful shutdown | 25 ms | 91 ms | n/a | Includes the Deco logout |

**Size.** `lar_plugin_deco` is 115.0 KiB of 4.3 MiB `.text` (2.6 %, `cargo bloat --profile bloat --crates`, beside the size result). `rsa`, `crypto_bigint`, `aes`, `cbc` and `md5` don't appear as crates of their own (inlined into the plugin or under `[Unknown]`). The binary grew 283 KB, over the 3 % ratchet; the `aarch64-apple-darwin` size baseline was raised on Jim's go-ahead (2026-11-11).

**Memory.** Both Phase 4 runs hold RSS at 12.9–13.2 MB for the first ~4 minutes and then settle near 9 MB, where Phase 3's run settled near 5.5 MB. The physical footprint (what macOS charges the process) did not grow (4.34 vs 4.46 MB), so the RSS step is allocator pages touched and kept, most likely by decrypting and parsing the Deco's answers every 30 s, not live data. The first run overlapped the live service's upgrade and restarts, so the second, quiet run sets the new RSS baseline (9,551,872 B, +59 %), with 10.4 MB to spare under the 20 MB ceiling. The real Deco's answers are much larger than the mock's (four units, ~50–66 kB of JSON each per poll, §2.1 of the Phase 4 plan), so wave 4's live run is the number to watch.

**Not measured yet:** the live idle run with the real Deco (Phase 4 plan §11 step 7), and the Linux baselines, which CI's footprint job reports after the push.

## Phase 5: the Z-Wave driver and plugin (Project Z)

*Measured 2026-11-12 06:35–06:57 PST on the same Mac mini, `release` profile, default features (now with `zwave`), HAOS VM down, no build running. Workload: Phase 4's (`dev/ci-config` against local `mock-ntfy`, `mock-cloud`, a two-device `mock-dyson` and `mock-deco`) plus `mock-zwave` on a pseudo-terminal from `dev/ci-config/mock-zwave.json`, sending a plain Battery Report every 30 s (`--chatter 30`). The API listened on 127.0.0.1:18124, because the live service holds 8124. A second idle run dropped `plugins/zwave.yaml` to show the plugin's own cost. Raw results: [`results/phase5/`](results/phase5/).*

| Metric | Phase 5 | Phase 4 | §3 target | Verdict |
|---|---|---|---|---|
| Binary size, stripped | **6.74 MB** (6,738,944 B) | 6.47 MB | ≤ 15 MB | Under (+267 KB, +4.13 %) |
| Idle RSS p50 / max / last (10 min), with `zwave` | 13.34 / 13.37 / 10.52 MB | 9.55 / 13.16 / 9.55 MB | ≤ 20 MB | Under; baseline raised, see below |
| Idle RSS p50 / max / last, without `zwave` | 9.06 / 13.16 / 9.88 MB | | | |
| Physical footprint, with / without `zwave` | **4.42 / 4.36 MB** | 4.34 MB | n/a | +65 KB for the plugin |
| Idle CPU, with / without `zwave` | 0.017 % / 0.015 % of one core | 0.012 % | < 0.5 % | Under |
| Threads | 3 | 3 | n/a | The serial port uses tokio's reactor, no extra thread |
| Startup to READY p50 / p95 (20 runs) | 11 / 20 ms | 10 / 19 ms | < 1 s | Under |
| Graceful shutdown | 24 ms | 25 ms | n/a | |

**Size.** `lar_plugin_zwave` is 132.7 KiB of `.text` (2.9 %, `cargo bloat --crates`, beside the size result). `lar_zwave`, `ccm`, `cmac` and `rustix` don't appear as crates of their own (inlined into the plugin or under `[Unknown]`); X25519 comes from `ring`, which was already linked. The binary grew 267 KB, over the 3 % ratchet; the `aarch64-apple-darwin` size baseline was raised on Jim's go-ahead (2026-11-12).

**Memory.** Both runs start near 13.2 MB RSS and later drop to about 9–10 MB, the macOS pattern Phase 4 described (allocator pages kept until the system takes them back). The run without `zwave` dropped after 90 s; the run with it held 13.3 MB for 6.5 minutes, so its p50 lands in the high part. Over the last 4 minutes the two runs average about 9.9 and 9.2 MB, and the physical footprint (what macOS charges the process) differs by 65 KB. So the driver's own idle cost is well inside §3's 3 MB, but the p50 RSS ratchet (+40 % against Phase 4's 9.55 MB) fails on this run. The `aarch64-apple-darwin` idle RSS baseline was raised to this run's p50 (13,336,576 B) on Jim's go-ahead (2026-11-12).

**Linux:** x86_64 from CI run 43366865470 (2026-11-13): binary 9,157,128 B (+4.5 %), idle RSS p50 11,087,872 B (+3.1 %); both are now the baselines.

**Not measured yet:** the idle run with the real stick and the 7 real sensors (wave 6 step 6).

## Phase 6: AirPlay to the HomePods (Project A)

*Measured 2026-11-13 06:50-07:20 UTC (2026-11-12 evening PST) on the same Mac mini, `release` profile, default features (now with `airplay`). **The machine was not quiet**: other Phase 6 agents were building and testing (load average about 2.5), and `xtask` waited on the shared `/tmp/lar-measure.lock`. The workload is smaller than Phase 5's: a scratch config with no other plugins and one `mock-airplay` speaker addressed by `host:` (discovery off), on port 18124. A second idle run dropped `plugins/airplay.yaml` (same binary) to show the plugin's own cost. So the RSS numbers do not compare with Phase 5's full workload. Raw results: [`results/phase6/`](results/phase6/).*

| Metric | Phase 6 | Phase 5 | §3 target | Verdict |
|---|---|---|---|---|
| Binary size, stripped | **7.07 MB** (7,071,888 B) | 6.74 MB | ≤ 15 MB | Under the ceiling; **+332,944 B (+4.94 %): over the 3 % ratchet and over D82's 200 KB target** |
| Idle RSS p50 / max / last (10 min), with `airplay` | 9.81 / 12.68 / 9.36 MB | n/a (different workload) | ≤ 20 MB | Under |
| Idle RSS p50 / max / last, without `airplay` | 8.63 / 9.34 / 8.67 MB | | | Plugin adds about 1.2 MB of RSS p50 |
| Physical footprint, with / without `airplay` | **3.90 / 3.46 MB** | | n/a | **+0.44 MB**, inside §3's 3 MB for the AirPlay sender |
| Idle CPU, with / without | 0.000 % / 0.002 % of one core | 0.017 % | < 0.5 % | Under |
| Threads | 3 | 3 | n/a | No extra thread |
| Startup to READY p50 / p95 (20 runs) | 7 / 11 ms | 11 / 20 ms | < 1 s | Under |
| Graceful shutdown | 17 ms | 24 ms | n/a | |

**Size.** `cargo bloat --crates` (beside the size result) shows `lar_plugin_airplay` 98.5 KiB and `lar_airplay` 84.8 KiB of `.text`, together 183.3 KiB. `lar_hap`, `crypto_bigint` and the `ring` parts don't appear as crates of their own (inlined or under `[Unknown]`), so the crate list alone understates the cost. The whole binary grew 325 KiB against the Phase 5 baseline, about 125 KB more than D82's 200 KB target, so the target is missed. **Decision (2026-11-13): Jim chose to raise the baseline rather than cut size.** The `aarch64-apple-darwin` size baseline in `budgets.toml` is now 7,071,888 B; the x86_64 Linux baseline follows from the first CI footprint run after the push. Possible later cuts, if size matters again: fewer `tracing` calls and format strings in `lar-airplay`, or a leaner plist codec.

**Memory.** The physical footprint (what macOS charges the process) rises 0.44 MB with the plugin, well inside the 3 MB limit. The RSS p50 difference (1.2 MB) includes allocator pages kept after the start-up pairing, as in earlier phases. The RSS baseline is not changed: this run has a different workload from Phase 5's.

**TODO for wave 6 (orchestrator, with the real speakers; not done by card E):**
- Idle run with the real HomePods: `cargo xtask idle --duration 10m --config "<live config>"` on a scratch copy (port 18124, service stopped for the run), with the real discovery every 10 minutes. Add the result here and decide the RSS baseline.
- Memory and CPU during a siren play (the 45 s clip is read into memory: about 8 MB while it plays) and the time to free it afterwards.
- Linux baselines from the CI footprint job after the push (the job now also runs `mock-airplay`).

## Live idle run with every real device (Phases 4, 5 and 6, wave steps)

*Measured 2026-11-13 19:42–19:52 PST on the Mac mini, `release` profile, default features, HAOS VM down. Config: a copy of the live config (API on 127.0.0.1:18124), so the run had the real Home Connect stream, both Dysons, the four Deco units, the LG ThinQ connection, ntfy, the Z-Wave stick with all 7 Ring sensors, and the four HomePods with discovery. The live service was stopped for the run, because only one program can own the stick. No automation was due during the run. Raw results: [`results/20261114T035325Z-jimMini-aarch64-apple-darwin-release-idle.json`](results/20261114T035325Z-jimMini-aarch64-apple-darwin-release-idle.json) with its samples.*

This one run covers the live measurement that Phase 4 (§11 step 7), Phase 5 (wave 6 step 6) and Phase 6 (wave 6 step 8) each still owed.

| Metric | Live, all plugins | Phase 3 live (Dysons, Home Connect, LG) | §3 target | Verdict |
|---|---|---|---|---|
| Idle RSS p50 / max / last (10 min) | **15.96 / 17.84 / 17.19 MB** | 12.71 / 16.30 MB | ≤ 20 MB | Under, with 2.2 MB to spare at the peak |
| Physical footprint | **6.57 MB** | | n/a | |
| Idle CPU | 0.102 % of one core | 0.038 % | < 0.5 % | Under |
| Threads | 4–6 | | n/a | More than the CI workload's 3: blocking-pool threads come and go |
| Wakeups | 8.6 per minute | | n/a | |
| Graceful shutdown | 1,029 ms | | n/a | Slower than the mock runs (17–25 ms): the real Deco logout and closing real connections |

**Reading it.** The RSS stays between 16 and 18 MB for the whole run instead of settling, so the peak is the number to watch: 17.84 MB leaves 2.2 MB under §3's 20 MB ceiling, with the comfort plugins (Phase 7) still to come. The physical footprint, what macOS charges the process, is 6.57 MB. CPU is 0.1 % of one core: the Deco poll (four units every 30 s, about 3.4 s each) is most of it. Both Dysons logged one "No route to host" right at start and connected about 1.5 s later; the stick answered within 0.4 s.

**Baselines unchanged.** `budgets.toml` compares the CI workload with mocks; this live run is not like for like and doesn't move a baseline.

## Phase 7: the alarm plugin, web sessions, the alarm page and the start trigger

*Measured 2026-11-15 03:40-04:20 UTC (2026-11-14 evening PST) on the same Mac mini, `release` profile, default features (now with `alarm`), commit f868052 plus the card E files. The live service kept running (pid 20141) and was not touched. The workload is `dev/ci-config` (now with `plugins/alarm.yaml`, one door) against the CI mocks (`mock-ntfy`, `mock-cloud`, `mock-dyson`, `mock-deco`, `mock-zwave` with chatter, one `mock-airplay`), with the API moved to port 18124 on a scratch copy. The machine was quiet apart from the live service. Raw results: [`results/phase7/`](results/phase7/).*

| Metric | Phase 7 | Phase 6 baseline | Ceiling or target | Verdict |
|---|---|---|---|---|
| Binary size, stripped | **7,304,800 B (7.30 MB)** | 7,071,888 B | ≤ 15 MB; ratchet +3 % | Under the ceiling; **+232,912 B (+3.29 %): over the 3 % ratchet. Not raised: the orchestrator decides with Jim** |
| Idle RSS p50 / max / last (10 min), with `alarm` | **14.11 / 14.14 / 14.14 MB** | 13.34 MB (Phase 5 workload) | ≤ 20 MB; ratchet +3 % | Under the ceiling; **+5.8 % against the stored baseline, which has no AirPlay (see below). Not raised** |
| Idle RSS p50 / max / last, without `alarm.yaml` (same binary) | 13.99 / 13.99 / 12.06 MB | | | The plugin adds about 0.12 MB of RSS p50 (D113: under 0.2 MB) |
| Physical footprint, with / without `alarm` | 4.95 / 4.57 MB | | n/a | +0.38 MB |
| Idle CPU | 0.015 % of one core | 0.000 % | < 0.5 % | Under |
| Threads | 3 | 3 | n/a | No extra thread |
| Graceful shutdown | 18 ms | 17 ms | n/a | |
| Startup to READY p50 / p95 (20 runs) | **1,024 / 3,096 ms** | 7 / 11 ms | < 1 s | **Over, but not the alarm**: see below |

**Size.** `cargo bloat --crates` (beside the size result) shows `lar_plugin_alarm` at 96.9 KiB of `.text`, inside D113's 100 KB target for the plugin. The other growth in the binary comes from the cards around it: `lar_api` +6.7 KiB (the alarm page and the persistent sessions), `lar_core` +2.1 KiB (`Ctx::state` and `subscribe`), `lar_automation` +1.8 KiB (the start trigger), `lar_config` +0.8 KiB, `std` +8.2 KiB and the unnamed part +15.4 KiB (serde and generic code for the new types). The `lar` CLI's alarm commands are in the unnamed part. Together this is +3.29 %, so the size ratchet is not met. `budgets.toml` is unchanged.

**Memory.** The stored RSS baseline (13,336,576 B) is from Phase 5's workload, which had no AirPlay speaker. Phase 6 found that the AirPlay plugin alone adds about 1.2 MB of RSS p50 and did not move the baseline. A run of the same binary without `alarm.yaml` gives 13.99 MB, so almost all of the +5.8 % is AirPlay, and the alarm's own share is 0.12 MB (+0.9 %). The ceiling (20 MB) is not close on this workload. The live peak was 17.84 MB on 2026-11-13; add the alarm's 0.12 MB to that.

**Startup.** READY took about 1 s at p50 on this machine with this workload. It is not the alarm: the same run with `alarm.yaml` removed gives 1,027 ms, and with `plugins/zwave.yaml` also removed it gives 13 ms. So the `zwave` plugin against `mock-zwave` is what takes the second (its setup talks to the fake stick). Phase 5 measured 11 ms with the same plugin, so something in that exchange changed since then (the mock's `--chatter`, the pseudo-terminal, or the plugin's own setup). That is outside card E's files and is reported as an open question for the orchestrator. The CI footprint job on Linux will show whether it appears there.

**Decision needed (orchestrator with Jim):** whether to raise the size baseline (7,071,888 to 7,304,800 B) and the RSS baseline (13,336,576 to 14,106,624 B), as in Phases 4 to 6, or to look for cuts. The alarm plugin itself meets its 100 KB and 0.2 MB targets.

