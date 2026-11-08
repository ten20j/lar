# X2: SQLite or redb

Recommendation: **keep SQLite** (the default `store-sqlite`). redb saves 0.52 MB of binary and about 0.05 MB of idle RSS, both under the 1 MB threshold. Both backends pass the crash test.

## Commands

All run from the worktree root with `CARGO_TARGET_DIR=/Users/jimhe/.cache/lar-target CARGO_BUILD_JOBS=4`, and `XTASK_RESULTS_DIR=<worktree>/bench/results/x2` for xtask.

```
cargo xtask size --profile release
cargo xtask size --profile release --no-default-features --features ntfy,store-redb
cargo run -p mock-ntfy -- --listen 127.0.0.1:28080 --keepalive-secs 45     # background, stopped afterwards
cargo xtask idle --config /tmp/lar-x2-config --duration 3m --warmup 30s --interval 10s --profile release
cargo xtask idle --config /tmp/lar-x2-config --duration 3m --warmup 30s --interval 10s --profile release --no-default-features --features ntfy,store-redb
cargo run -p lar-store --release --example write_latency --features sqlite,redb -- --backend <b> --count 1000 --path /tmp/x2-<b>.db
cargo run -p lar-store --release --example crash_loop   --features sqlite,redb -- --backend <b> --path /tmp/x2-crash-<b>.db --iterations 100
```

`/tmp/lar-x2-config` is `dev/ci-config` with `api.listen: 127.0.0.1:28124` and ntfy `server: http://127.0.0.1:28080`. The store file (`lar.db`) was deleted between the two idle runs.

## Numbers (Mac, aarch64-apple-darwin, release)

| | SQLite (default) | redb | difference | result |
|---|---|---|---|---|
| stripped binary | 5,933,056 B | 5,409,920 B | redb -523,136 B (0.52 MB) | [sqlite](../results/x2/20261108T035934Z-jimMini-aarch64-apple-darwin-release-size.json), [redb](../results/x2/20261108T040226Z-jimMini-aarch64-apple-darwin-release-size.json) |
| idle RSS p50 | 4,997,120 B | 4,947,968 B | redb -49,152 B (0.05 MB) | [sqlite](../results/x2/20261108T041308Z-jimMini-aarch64-apple-darwin-release-idle.json), [redb](../results/x2/20261108T040840Z-jimMini-aarch64-apple-darwin-release-idle.json) |
| idle RSS max | 8,716,288 B | 7,716,864 B | startup peak, noisy | same |
| idle RSS last | 4,276,224 B | 4,947,968 B | noisy | same |
| idle CPU / wakeups / threads | 0 % / 0 per min / 2 | 0 % / 0 per min / 2 | none | same |
| shutdown | 31 ms | 55 ms | | same |
| `put_state` p50 (1000 writes) | 4000 us | 3992 us | none | [write_latency.txt](../results/x2/write_latency.txt) |
| `put_state` p99 | 7972 us | 6282 us | redb lower | same |
| `put_state` max | 14961 us | 16826 us | | same |
| crash test (100 SIGKILLs) | 0 failures, 6352 acked writes | 0 failures, 6087 acked writes | | [sqlite](../results/x2/crash-sqlite.txt), [redb](../results/x2/crash-redb.txt) |

## Rule applied (phase-0-plan §10)

"SQLite, unless redb saves > 1 MB of binary or > 1 MB of RSS." Binary saving is 0.52 MB and RSS saving is 0.05 MB (p50), so SQLite stays. It passes the crash test (0 of 100 iterations lost an acknowledged write or failed to open). The `sqlite3` CLI keeps the store inspectable, and SQL suits Phase 1's run history and traces. The two backends have the same write latency, since both are fsync-bound.

## Crash test

`crates/lar-store/examples/crash_loop.rs`. The parent respawns itself 100 times in child mode. Each child opens the same store file and writes `put_state` in a loop with a counter that carries on across iterations, printing `ACK <n>` (flushed) after each call returns. The parent SIGKILLs it (`Child::kill`) after a random 50-500 ms, reopens the store, and checks the counter is at least the last ACK. Every iteration prints a line; the run exits non-zero on any open failure or missing acknowledged write. Across the 200 iterations the store held acked+1 in 196 (a write that committed but was killed before its ACK printed) and exactly acked in 4, as expected.

## Caveats and unverified

- A SIGKILL leaves the OS running, so the page cache survives. It tests process-crash atomicity, not power loss. Whether `fullfsync` / `Durability::Immediate` really reach the medium is untested here.
- The Pi's SD card was not measured (no Pi exists), so write latency there is unknown. SD fsync latency is typically far worse than this Mac's SSD; both engines are fsync-bound, so expect them to stay similar, but that is unmeasured. The 1 MB thresholds are also unmeasured on aarch64 Linux.
- The Mac's `fullfsync` makes writes about 4 ms each. Linux `fsync` numbers will differ.
- Noise: three other experiment agents were building at the same time. The idle runs took the machine-wide lock, but builds from other agents could still have run during them. Idle RSS max and last vary by about 1 MB between runs for that reason; the p50 is steadier. A single run per variant, so the 0.05 MB RSS difference is within noise. Wave 5 should re-measure on a quiet machine.
- Both idle runs used a fresh, empty store, so the RSS figures do not cover a large database.

## Harness change (kept)

`IdleArgs` and `StartupArgs` gained `--no-default-features`, passed through to the cargo build in `xtask/src/idle.rs` and `startup.rs`. The `--host` (ssh) paths in `remote.rs` build via `cross::build`, which does not take the flag; remote runs are unchanged.
