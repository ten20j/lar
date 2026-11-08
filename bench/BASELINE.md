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
| 6 h soak | *running since 20:52 PST; see below* | RSS flat over the run | Pending |

## Linux (cross-built, size only)

No Linux host or Raspberry Pi was available, so these binaries were built and checked with `file` but never run. From experiment X3, measured at `opt-level = "s"` before the wave 4 changes, so the shipped sizes are smaller:

| Target | Size |
|---|---|
| aarch64, static musl + webpki-roots (recommended) | 5.99 MB |
| aarch64, glibc 2.36 + webpki-roots | 6.10 MB |
| armv7, glibc 2.36 + webpki-roots | 5.79 MB |
| x86_64, static musl + webpki-roots | 6.51 MB |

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

- **TLS appears to dominate idle memory.** The same binary idled at about 5 MB RSS against a local plain-HTTP mock (X2), versus 10 MB with a live TLS stream to ntfy.sh.
- **Wakeups read 0 on macOS**, which may mean the sampler doesn't capture them rather than a true zero.
- **Still owed:** any run on Linux, the Pi Zero 2 W claim, power-loss durability (the crash test kills the process, not the power), and CI (no GitHub repo yet).

## 6 h soak

*Pending. Started 2026-11-07 20:52 PST and runs 6 h (Jim shortened it from 24 h), so it crosses one midnight PST. Pass criteria (Phase 0 plan §11, scaled to 6 h): RSS at 6 h within 10 % of RSS at 1 h with no upward trend, the midnight tick fired once at 00:00:00 ± 1 s, and no unexpected plugin restarts.*
