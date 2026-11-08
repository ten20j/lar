# X4: what makes the binary big, and can it shrink?

Host: Mac mini (aarch64-apple-darwin), default features `ntfy` + `store-sqlite`, `release` profile
(`opt-level = "s"`, fat LTO, strip). Baseline: **5,933,056 bytes (5.93 MB)** stripped.
Raw results: `bench/results/x4/*.json` (one per build, plus the `.bloat.txt` that `xtask size` saves
next to each). Crate table: `bench/findings/X4-bloat-crates.txt`.

## Commands

```
cargo install --locked cargo-bloat                         # 0.12.1
cargo bloat --profile bloat -p lar --crates -n 30           # -> X4-bloat-crates.txt
cargo xtask size --profile release                          # one per trial (XTASK_RESULTS_DIR=bench/results/x4)
cargo tree -p lar -e normal -i regex                        # "did not match any packages": no regex in the build
cargo tree -p lar -e normal [--target T] -i jiff-tzdb-platform   # jiff tz database check
cargo test -p lar-automation -p lar-config -p lar-plugin-api -p lar
cargo test -p lar-store --features sqlite,conformance       # store conformance suite, with the SQLite flags trial
LIBSQLITE3_FLAGS="..." cargo xtask size --profile release   # SQLite trial
```

## 1. Breakdown

`cargo bloat` counts only `.text` (4.1 MiB of a 7.7 MiB unstripped file). The stripped release binary
is 5.66 MiB; the other ~1.5 MiB is read-only data (SQLite keyword and parser tables, rustls and
minijinja strings, unwind info) that bloat does not attribute. Treat the table as a ranking, not as
a share of the 5.93 MB.

| # | Crate | .text | Notes |
|---|---|---|---|
| 1 | [Unknown] | 885.6 KiB | Almost all of it is the bundled SQLite C amalgamation (`sqlite3VdbeExec`, `sqlite3Pragma`, ...), plus ring's assembly |
| 2 | std | 474.8 KiB | Fixed cost (no `build-std` on stable) |
| 3 | minijinja | 439.9 KiB | Default features; trimming saves only ~97 KB (see trials) |
| 4 | serde_saphyr | 328.4 KiB | The YAML parser (`granit_parser`) |
| 5 | rustls | 285.1 KiB | Needed |
| 6 | lar_config | 257.4 KiB | Serde-derive code instantiated over the saphyr deserializer (`load::load` alone is 27.7 KiB); the derive output is not a separate dependency, so there is nothing to swap |
| 7 | reqwest | 172.5 KiB | Already minimal: only `rustls-no-provider` + `json` |
| 8 | clap_builder | 126.3 KiB | Plus clap_lex, strsim and anstyle in the small crates; the whole clap cost is ~178 KB measured |
| 9 | jiff | 113.5 KiB | |
| 10 | ring | 101.5 KiB | Needed |

Next: lar_api 79.5, annotate_snippets 73.8 (saphyr's error renderer), tokio 73.4, lar_plugin_ntfy 62.3,
lar 59.1, libsqlite3_sys 56.8 (Rust side only), hyper_util 51.6 KiB. The remaining 59 crates total 150 KiB.

Surprises and non-findings:
- **No `regex`** anywhere in the tree (the `filter::Targets` choice works). No `nu-ansi-term` either once `ansi` is off.
- axum (29 KiB) is not worth trimming; the `http1,tokio,json` feature set is already minimal.
- reqwest has no further droppable features: the only optional ones left are `json` (free to drop, see below) and `rustls-no-provider` itself.
- `rustls-platform-verifier` is pulled in unconditionally by `rustls-no-provider`, so the `webpki-roots` feature can only add to the binary, never replace the platform verifier.

## 2. Trials

All deltas are measured with `cargo xtask size --profile release`. The trials were stacked in the
order below, and each delta is against the previous row (the changes touch separate code, so they
are close to additive). I re-measured the borderline lexopt swap alone against the pristine
baseline: it gave the same number.

| Trial | Stripped size | Delta | Result |
|---|---|---|---|
| Baseline | 5,933,056 | n/a | |
| tracing-subscriber without `ansi` | 5,933,040 | -16 B | Nothing. The code already calls `with_ansi(false)`. Removes `nu-ansi-term` from the tree for free; harmless but pointless |
| minijinja `default-features = false, features = ["builtins"]` | 5,833,712 | **-99,344 B (-97 KB)** | `cargo test -p lar-automation` passes; `cargo check -p lar-api --features ui` passes. Drops `debug`, `macros`, `multi_template`, `adjacent_loop_items`, `std_collections` |
| reqwest without `json` (ntfy uses `.body(body.to_string())` and `serde_json::from_slice`) | 5,833,728 | +16 B | Nothing: serde_json is linked anyway. Not worth the churn; `crates/lar/tests/e2e.rs` also uses `Response::json()` |
| `webpki-roots` feature **on** (`--features ntfy,store-sqlite,webpki-roots`) | 5,883,728 | **+50,016 B (+49 KB)** | The bundled Mozilla roots cost 49 KB. Cheap; Linux builds that may lack a CA bundle can afford them |
| jiff `default-features = false, features = ["serde","std","tz-system","tzdb-zoneinfo"]` | 5,800,576 | -33,152 B (-32 KB) | Tests pass. Drops `tz-fat`, `perf-inline`, `tzdb-concatenated` and `tzdb-bundle-platform` |
| **clap -> lexopt 0.3** (hand-written parser; `--help`, `--version`, errors) | 5,618,352 | **-182,224 B (-178 KB)** | `cargo test -p lar` (end-to-end) passes. Alone against the baseline: 5,750,864 (-182,192 B). Under the 200 KB rule |
| serde-saphyr `default-features = false, features = ["deserialize"]` | 5,568,704 | -49,648 B (-48 KB) | Drops `serialize` (base64, zmij, nohash-hasher) and `comments`. Nothing in the repo serializes YAML. config/plugin-api tests pass |
| rustls without `tls12` | 5,568,704 | 0 | Cargo keeps `tls12` on regardless, because `hyper-rustls` and `tokio-rustls` enable it through reqwest. Cannot be removed without patching reqwest |
| **SQLite compile flags** via `LIBSQLITE3_FLAGS` (see the diff) | 5,233,408 | **-335,296 B (-327 KB)** | Store conformance suite passes, `cargo test -p lar` passes |
| Total of all kept trials | 5,233,408 | **-699,648 B (-11.8 %)** | |

Not trialled, and why:
- **argh**: not clearly simpler than lexopt here, so I did not build it.
- **jiff time zone database**: confirmed that none is bundled on macOS, Linux gnu or musl. `jiff-tzdb-platform` and `jiff-tzdb` appear in `cargo tree --target x86_64-pc-windows-msvc` only. So `tzdb-bundle-platform` costs nothing on our targets; the trial above only removes `tz-fat` and friends.
- **axum features**: crate is 29 KiB.
- **Crates over 300 KB with a lighter option**: of the five (`[Unknown]`/SQLite, std, minijinja, serde_saphyr, rustls) only SQLite and minijinja have knobs. serde_saphyr has no lighter maintained YAML alternative with serde support and good error spans; std is fixed; rustls is needed.

## 3. What each swap would cost Phase 1

- **SQLite flags** (recommended). Removes FTS3, FTS5, R-tree, STAT4, SOUNDEX, the `dbstat` virtual table, extension loading, deprecated APIs, the progress handler and shared cache; sets `DEFAULT_MEMSTATUS=0`. Phase 1 stores state history, run history and traces. None of that needs full-text search, spatial indexes or extension loading. JSON functions are kept (built in since SQLite 3.38). Losses: `sqlite3` CLI users cannot query `dbstat`; no full-text search over traces unless the flag is restored later (it is one line). STAT4 only helps the query planner on large skewed tables. Risk: the flags are set for every build in the workspace, including tests, so a test that relied on FTS would fail loudly (none do).
- **clap -> lexopt** (-178 KB, under the 200 KB rule). Loses generated `--help`, usage and "did you mean" errors, derive-based subcommands and value validation. Phase 1 adds `lar run <automation>` and more subcommands (`lar check`, `lar serve`, probably `lar states`, `lar call`), so the hand-written parser and help text grow with each one. The xtask crate keeps clap, so nothing else changes. Not recommended by the rule; take it only if the budget gets tight. The diff is below.
- **minijinja trimmed** (-97 KB, under the rule). `features = ["builtins"]` keeps the filters Phase 1 needs (`map`, `join`, `default`). It loses `macros`, `multi_template` (needed for `{% extends %}`/`{% include %}` in the UI) and `debug` (source context in template errors, which main plan section 5.2's "typo should fail loudly" wants). Phase 1's UI and `wait_template` would need to put them back. Not recommended.
- **serde-saphyr `deserialize` only** (-48 KB, under the rule). Loses nothing today. Free if Phase 1 never writes YAML (the HA importer and config UI might: saphyr `serialize` is then one feature flag back).
- **jiff trimmed** (-32 KB, under the rule). Loses the embedded Windows tz database (irrelevant until Windows is a target) and `tz-fat` runtime speed-ups (not needed). Free for now.
- **webpki-roots** is +49 KB; keep it as an opt-in Linux feature as planned.

## 4. Recommendation (rule: more than 200 KB each, nothing lost that Phase 1 needs)

| Swap | Saving | Recommend? |
|---|---|---|
| SQLite `LIBSQLITE3_FLAGS` trim | 327 KB | **Yes** |
| clap -> lexopt | 178 KB | No by the rule (borderline; trade-off above) |
| minijinja `builtins` only | 97 KB | No (loses features Phase 1's UI and errors want) |
| serde-saphyr `deserialize` only | 48 KB | Under the rule, but costs nothing; optional |
| jiff trimmed | 32 KB | Under the rule, but costs nothing on Mac and Linux; optional |
| `ansi` off, reqwest without `json`, rustls without `tls12` | ~0 | No |

Taking only the SQLite change brings the Mac binary to about 5.60 MB (-5.7 %). Adding the two free
ones (saphyr, jiff) gives about 5.51 MB (-7.0 %). Everything trialled together (including lexopt and
trimmed minijinja) measured 5.23 MB (-11.8 %).

Note for X2 (SQLite versus redb): the SQLite figure there should be re-read with this trim in mind;
it shrinks SQLite by about 327 KB, so redb's advantage against the 1 MB rule is smaller than the
default-flag numbers suggest.

## 5. Diffs

### SQLite flags (recommended)

`.cargo/config.toml` is new for `[env]`; it sits next to the existing `[alias]` table. `-U` flags
come last in `libsqlite3-sys`'s `LIBSQLITE3_FLAGS` handling, so they override its built-in `-D`s
(verified: the size dropped 327 KB).

```diff
--- a/.cargo/config.toml
+++ b/.cargo/config.toml
@@ -1,2 +1,10 @@
 [alias]
 xtask = "run --package xtask --"
+
+# Trim the bundled SQLite (X4): no FTS3/FTS5, R-tree, STAT4, SOUNDEX, dbstat, extension loading,
+# deprecated APIs, progress handler or shared cache. JSON functions stay. Saves about 327 KB.
+[env]
+LIBSQLITE3_FLAGS = "-USQLITE_ENABLE_FTS3 -USQLITE_ENABLE_FTS3_PARENTHESIS -USQLITE_ENABLE_FTS5 -USQLITE_ENABLE_RTREE -USQLITE_ENABLE_STAT4 -USQLITE_SOUNDEX -USQLITE_ENABLE_DBSTAT_VTAB -USQLITE_ENABLE_LOAD_EXTENSION -DSQLITE_OMIT_LOAD_EXTENSION -DSQLITE_OMIT_DEPRECATED -DSQLITE_OMIT_PROGRESS_CALLBACK -DSQLITE_OMIT_SHARED_CACHE -DSQLITE_DEFAULT_MEMSTATUS=0"
```

(Check the `[alias]` hunk against the real file; I only measured with the variable set in the
shell. Cargo's `[env]` also reaches build scripts, which is what `libsqlite3-sys` needs.)

### Optional, free: serde-saphyr and jiff

```diff
--- a/Cargo.toml
+++ b/Cargo.toml
@@ -31,9 +31,9 @@
-serde-saphyr = "2.1.1"
-jiff = { version = "0.2.40", features = ["serde"] }
+serde-saphyr = { version = "2.1.1", default-features = false, features = ["deserialize"] }
+jiff = { version = "0.2.40", default-features = false, features = ["serde", "std", "tz-system", "tzdb-zoneinfo"] }
```

(Windows would need `tzdb-bundle-platform` back for time zone names; add it under a
`[target.'cfg(windows)'.dependencies]` entry when that target arrives.)

### Not recommended, for the record: clap -> lexopt

```diff
--- a/crates/lar/Cargo.toml
+++ b/crates/lar/Cargo.toml
-clap.workspace = true
+lexopt = "0.3"
--- a/crates/lar/src/main.rs
+++ b/crates/lar/src/main.rs
-use clap::{Parser, Subcommand};
@@
-/// Lar: a small home-automation hub.
-#[derive(Parser)]
-#[command(version, about)]
-struct Cli {
-    #[command(subcommand)]
-    command: Command,
-}
-
-#[derive(Subcommand)]
-enum Command {
-    /// Run the hub.
-    Serve {
-        /// The config directory.
-        #[arg(long)]
-        config: PathBuf,
-        /// Exit as soon as READY is printed (used to time startup).
-        #[arg(long)]
-        exit_when_ready: bool,
-    },
-    /// Check a config directory and print every problem.
-    Check {
-        /// The config directory.
-        #[arg(long)]
-        config: PathBuf,
-    },
-}
-
-fn main() -> ExitCode {
-    let started = Instant::now();
-    match Cli::parse().command {
+const USAGE: &str = "Lar: a small home-automation hub.\n\n\
+Usage: lar <COMMAND>\n\n\
+Commands:\n  serve  Run the hub (--config <DIR> [--exit-when-ready])\n  check  Check a config directory (--config <DIR>)\n";
+
+enum Command {
+    Serve { config: PathBuf, exit_when_ready: bool },
+    Check { config: PathBuf },
+}
+
+fn parse_args() -> Result<Command, lexopt::Error> {
+    use lexopt::prelude::*;
+    let mut parser = lexopt::Parser::from_env();
+    let mut config: Option<PathBuf> = None;
+    let mut exit_when_ready = false;
+    let mut sub: Option<String> = None;
+    while let Some(arg) = parser.next()? {
+        match arg {
+            Long("config") => config = Some(parser.value()?.into()),
+            Long("exit-when-ready") => exit_when_ready = true,
+            Long("help") | Short('h') => { print!("{USAGE}"); std::process::exit(0); }
+            Long("version") | Short('V') => {
+                println!("lar {}", env!("CARGO_PKG_VERSION"));
+                std::process::exit(0);
+            }
+            Value(v) if sub.is_none() => sub = Some(v.string()?),
+            _ => return Err(arg.unexpected()),
+        }
+    }
+    let config = config.ok_or("missing --config")?;
+    match sub.as_deref() {
+        Some("serve") => Ok(Command::Serve { config, exit_when_ready }),
+        Some("check") => Ok(Command::Check { config }),
+        _ => Err("expected a command: serve or check".into()),
+    }
+}
+
+fn main() -> ExitCode {
+    let started = Instant::now();
+    let command = match parse_args() {
+        Ok(c) => c,
+        Err(e) => {
+            eprintln!("error: {e}\n\n{USAGE}");
+            return ExitCode::from(2);
+        }
+    };
+    match command {
```

### Not recommended: minijinja

```diff
-minijinja = "3.1.0"
+minijinja = { version = "3.1.0", default-features = false, features = ["builtins"] }
```
