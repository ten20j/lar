# X1: opt-level `s`, `z` or `3`

Measured 2026-11-08 (UTC) on the Mac mini (aarch64-apple-darwin), git `fed0c60` plus this branch's
uncommitted example, so the result JSONs say `dirty: true`. Default features (`ntfy`, `store-sqlite`).
No Raspberry Pi exists (phase-0-plan §13), so nothing here ran on Linux or on a Pi.

## What I ran

All with `CARGO_TARGET_DIR=/Users/jimhe/.cache/lar-target`, `XTASK_RESULTS_DIR=<worktree>/bench/results/x1` for xtask.
`<P>` is `release` (s), `release-oz` (z), `release-o3` (3).

```
cargo xtask size --profile <P>
cargo xtask cross --target aarch64-unknown-linux-gnu.2.36 --profile <P>
cargo xtask startup --config /tmp/lar-x1-config --runs 20 --profile <P>     # two rounds
cargo run -p lar-core --example tls_bench --profile <P>                     # once via cargo, then
                                                                            # 7 interleaved runs of the built binary
```

`/tmp/lar-x1-config` is `dev/ci-config` with `api.listen: 127.0.0.1:18124` and the ntfy plugin's
`server: http://127.0.0.1:18999` (nothing listens there).
`tls_bench` is `crates/lar-core/examples/tls_bench.rs`: in-process rustls server thread on `127.0.0.1:0`,
rcgen self-signed cert for `localhost`, ring provider on both sides, resumption disabled, 20 full
handshakes each on a new connection, 1 KB echoed each time. The timer covers the client's
handshake only (first byte to handshake complete, loopback, so it includes the server's work), not the 1 KB.
Adding `rcgen` as a dev-dependency added only rcgen's own dependencies to `Cargo.lock` (ring, time,
x509-parser, pem, yasna...); no aws-lc-rs.

## Numbers (Mac)

| | s (`release`) | z (`release-oz`) | 3 (`release-o3`) |
|---|---|---|---|
| Mac stripped size | 5,933,056 B | 4,675,360 B (**-21.2 %**) | 7,831,744 B (+32.0 %) |
| Linux aarch64-gnu.2.36 size (cross) | 6,035,608 B | 5,523,096 B (**-8.5 %**) | 7,886,488 B (+30.7 %) |
| Startup READY p50 / p95 (round 2) | 2 / 2 ms | 2 / 4 ms | 2 / 4 ms |
| Startup wall p50 (round 2) | 6.07 ms | 6.50 ms (+7 %) | 6.05 ms (-0.2 %) |
| TLS handshake p50, median of 7 runs | 0.364 ms | 0.401 ms (**+10 %**) | 0.357 ms (-2 %) |
| TLS handshake p95, median of 7 runs | 0.391 ms | 0.429 ms | 0.381 ms |

Result JSONs (all in `bench/results/x1/`, prefix `2026110`):
- Mac size: `...T040545Z-...-release-size.json`, `...T040717Z-...-release-oz-size.json`, `...T040817Z-...-release-o3-size.json`
- Linux size: `...T041126Z-jimMini-aarch64-unknown-linux-gnu-release-size.json`, `...T041222Z-...-release-oz-size.json`, `...T041357Z-...-release-o3-size.json`
- Startup round 2 (used in the table): `...T041718Z-...-release-startup.json`, `...T041755Z-...-release-oz-startup.json`, `...T041849Z-...-release-o3-startup.json`
- Startup round 1 (noisy, other agents were building; not used): `...T041454Z`, `...T041507Z`, `...T041509Z`
- TLS has no JSON (the example prints only). Raw per-run p50 (ms), s / z / 3, in order: first run via `cargo run` 0.339 / 0.841 / 0.333;
  then seven interleaved runs: s 0.343 0.365 0.364 0.370 0.354 0.376 0.358; z 0.359 0.392 0.404 0.409 0.405 0.391 0.401; 3 0.319 0.364 0.363 0.354 0.357 0.363 0.355.
  (The very first `cargo run` of z, 0.841 ms, and the first-ever run of s, 0.807 ms, were noise from concurrent builds.)

## Rule applied (phase-0-plan §10)

The rule says "on the Pi"; I applied it to the Mac numbers, as instructed.

- Switch to z if >= 8 % smaller and nothing > 15 % slower: z is 21.2 % smaller on the Mac and 8.5 % smaller on the Linux cross build (just over the line); the slowest thing is TLS at +10 %, startup is +0 to +7 % and within noise. **Rule says switch to z.**
- Switch to 3 only if something is > 30 % faster: nothing is (TLS -2 %, startup equal), and it costs +31 % size. **No.**

## Recommendation

Switch the `release` profile to `opt-level = "z"`. Caveats that decide how firm that is:
- The Linux size gain (8.5 %) is only just above the 8 % bar. The Mac gain is much bigger because SQLite's C code and
  Mach-O layout behave differently; the Pi will look like the Linux number. Wave 5 should re-measure on a quiet machine
  and the real Pi if one exists by then.
- The TLS cost of z is real but tiny (+0.04 ms per handshake). ring's hot paths are hand-written assembly, so opt-level barely
  touches them; the 10 % is the surrounding Rust. On a Pi the same ratio would be ~10x larger in absolute terms, still a few ms.
- Startup is indistinguishable (READY is reported in whole ms, so the harness can't resolve a 7 % difference at 2 ms).

Patch to root `Cargo.toml` (not applied; the orchestrator decides):

```diff
 [profile.release]
-opt-level = "s"        # provisional until X1
+opt-level = "z"        # X1: -21 % size on the Mac, -8.5 % on aarch64 Linux, <= 10 % slower TLS
```

and then `release-oz` becomes redundant (and `release-o3`/`release-oz` could stay as comparison profiles, or be removed).
If `release` changes, `budgets.toml` size baselines for the release profile need re-baselining (budgets ratchet on `release` only).

## Unverified

- Nothing ran on a Pi or on Linux, only the Mac and cross-build sizes. Pi speed differences between `s`, `z` and `3` are unmeasured.
- Timings were taken while three other experiment agents were building; round 1 of startup was visibly disturbed
  (oz p50 5 ms, o3 4 ms vs 2 ms in round 2), so only round 2 is used. TLS numbers are from interleaved runs, which spreads
  the noise but doesn't remove it. Wave 5 must redo them quietly.
- All three agents share one target dir, and builds of `lar` for the same profile from different worktrees overwrite `target/<profile>/lar`.
  `xtask size`/`startup` rebuild before measuring (cargo's fingerprints differ per worktree path), so I believe each measured binary is mine, but I did not verify by hash.
- Only one workload (idle config, one automation) and only the handshake path of TLS; no throughput, and no full-request (reqwest) benchmark.
- Idle RSS and CPU were not part of X1 and were not measured.
