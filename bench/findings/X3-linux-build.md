# X3: Linux build (glibc or static musl; system allocator or mimalloc)

Status: size measured by cross-build; **RSS and startup not measured** (no Linux machine or Pi here; plan section 13).
The recommendation below is provisional.

## Commands

Run from the worktree root, with `XTASK_RESULTS_DIR=<worktree>/bench/results/x3`, `CARGO_TARGET_DIR=/Users/jimhe/.cache/lar-target`, `CARGO_BUILD_JOBS=4`:

```
cargo xtask cross --profile release --target aarch64-unknown-linux-gnu.2.36
cargo xtask cross --profile release --target aarch64-unknown-linux-gnu.2.36 --features webpki-roots
cargo xtask cross --profile release --target aarch64-unknown-linux-musl --features webpki-roots
cargo xtask cross --profile release --target aarch64-unknown-linux-musl --features webpki-roots,mimalloc
cargo xtask cross --profile release --target armv7-unknown-linux-gnueabihf.2.36 --features webpki-roots
cargo xtask cross --profile release --target x86_64-unknown-linux-musl --features webpki-roots
file <target-dir>/<triple>/release/lar
```

Release profile: `opt-level = "s"` (provisional until X1), fat LTO, `codegen-units = 1`, `strip = true`.
Default features (`ntfy`, `store-sqlite`) are always on; "+" below means added features.

## Results

| # | Target | Features added | Stripped size (bytes) | MB | `file` |
|---|---|---|---|---|---|
| 1 | aarch64-gnu (glibc 2.36) | none (platform verifier) | 6,035,608 | 6.04 | ELF aarch64 PIE, dynamic (`/lib/ld-linux-aarch64.so.1`), stripped |
| 2 | aarch64-gnu (glibc 2.36) | webpki-roots | 6,104,216 | 6.10 | ELF aarch64 PIE, dynamic, stripped |
| 3 | aarch64-musl | webpki-roots | 5,985,136 | 5.99 | ELF aarch64, **static**, stripped (see note) |
| 4 | aarch64-musl | webpki-roots, mimalloc | 6,097,448 | 6.10 | ELF aarch64, **static**, stripped |
| 5 | armv7-gnueabihf (glibc 2.36) | webpki-roots | 5,794,524 | 5.79 | ELF 32-bit ARM EABI5 PIE, dynamic (`/lib/ld-linux-armhf.so.3`), stripped |
| 6 | x86_64-musl | webpki-roots | 6,510,896 | 6.51 | ELF x86-64, **static**, stripped |

Notes:
- All six builds succeeded. **mimalloc's C code compiles and links under zig with musl**; no error to record.
- `file` was run on the binaries left in the shared target dir after the last build of each triple. For aarch64-gnu that is variant 2, for aarch64-musl variant 4 (mimalloc), for the others the only variant. Variant 3 was not inspected separately; it uses the same target and linker, and the musl target is static by default, so it is static too. This is inferred, not observed.
- `file` reports "stripped" for all, as expected from `strip = true`. The size JSONs record the stripped size.
- Deltas: webpki-roots +68.6 KB (gnu); musl vs gnu -119 KB (both with webpki-roots); mimalloc +112 KB on musl.
- No recent `aarch64-apple-darwin` release result JSON exists in `bench/results/`, so the Mac comparison is skipped.
- Result JSONs: `bench/results/x3/*.json` (one per build, timestamped; order of timestamps matches the table).
- Builds ran under contention with other agents sharing the target dir; build times (1 to 2.5 min) are not meaningful.

## Decision rule (section 10), applied as far as the data allows

"Prefer static musl unless its idle RSS is more than 1 MB worse or its startup more than 2x slower. Add mimalloc only if it fixes a measured problem."

- Size: musl is smaller than glibc (5.99 vs 6.10 MB), so size does not argue against musl.
- RSS and startup: **not measured**, so the rule's exceptions cannot be evaluated. By default the rule says musl.
- mimalloc: no measured problem exists (no RSS or throughput data), and it costs +112 KB and a C build dependency. The rule says do not add it.
- Shipping: static musl is one file with no glibc version dependency. It fits the `FROM scratch` Docker image idea (variant 6 is static and stripped, so it should run in an empty image; its TLS roots are embedded, so it does not need `/etc/ssl`). The glibc build needs a Pi OS with glibc 2.36 or newer (Bookworm or later); older Pi OS images would not run it.
- Known musl risk: musl's malloc is slower than glibc's under multi-threaded allocation and can fragment more. That is exactly what idle RSS and the soak test would show, and why mimalloc is the fallback, but it is unmeasured here.
- TLS roots: the platform verifier fails at startup with no CA bundle (card T). A `FROM scratch` image or a minimal Pi image has none. Every Linux build should enable `webpki-roots`; the cost is 68.6 KB. Variant 1 (platform verifier) is only worth shipping where a system CA bundle is guaranteed, which we cannot guarantee.

## Provisional recommendation

- **Linux release builds: static musl, features `webpki-roots`, system allocator** (no mimalloc).
  - Pi (64-bit OS): `aarch64-unknown-linux-musl`.
  - Docker `FROM scratch` / x86_64 servers: `x86_64-unknown-linux-musl`.
  - 32-bit Pi OS: no musl armv7 build was measured. If it is needed, build `armv7-unknown-linux-musleabihf` (not tried) or fall back to variant 5 (glibc 2.36, dynamic).
- Keep `mimalloc` as an opt-in feature; revisit only if the runtime checks below show musl worse than the glibc build by more than the rule allows, or show allocator-bound slowness.
- Keep glibc `.2.36` as the documented fallback, always with `webpki-roots`.

### Patch: make the CI cross job build what we would ship

`.github/workflows/ci.yml` `cross` job currently runs `cargo xtask cross --target ...` with the default (dev) profile and no features, so it would not test the shipping configuration. Suggested diff (not applied; this experiment changes no source or CI):

```diff
-      - run: cargo xtask cross --target ${{ matrix.target }}
+      - run: cargo xtask cross --profile release --features webpki-roots --target ${{ matrix.target }}
       - name: Measure binary size
-        run: cargo xtask size --target ${{ matrix.target }} | tee -a "$GITHUB_STEP_SUMMARY"
+        run: cargo xtask size --profile release --features webpki-roots --target ${{ matrix.target }} | tee -a "$GITHUB_STEP_SUMMARY"
```

Check that `xtask size` accepts `--profile` and `--features` before applying. Optionally add a matrix entry `aarch64-unknown-linux-musl` with `features: webpki-roots,mimalloc` so the C build keeps compiling in CI.

## Runtime checks still owed

None of these can run here (no Linux host, no Pi).

1. **CI footprint job on x86_64 Linux** (`ubuntu-latest`, once the GitHub repo exists): idle RSS and startup for `x86_64-unknown-linux-gnu` vs `x86_64-unknown-linux-musl`, each with and without `mimalloc`, `webpki-roots` on. This is the first real data on the rule's 1 MB RSS and 2x startup thresholds. It is x86_64, so it only indicates the Pi.
2. **Run the static musl and glibc binaries on any Linux** (CI, or Docker Desktop on this Mac running `linux/arm64`): confirm startup with no CA bundle succeeds (`FROM scratch` image with variant 3/6), and that an HTTPS call (ntfy) works using `webpki-roots`. Not done here: Docker was not used and nothing was executed.
3. **Raspberry Pi (Zero 2 W or similar), if one is ever bought**: idle RSS, startup and soak RSS for aarch64-gnu, aarch64-musl, aarch64-musl+mimalloc; armv7 if the Pi runs a 32-bit OS. This is what the plan's original X3 asked for, and the Pi Zero 2 W claim stays untested until then.
4. Allocator behaviour under the soak (fragmentation over time on musl) is only visible in a long run; include it in the soak job when Linux hardware exists.
