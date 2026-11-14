# Lar Phase 4: implementation plan (presence: who is home)

*Companion to [rust-home-hub-plan.md](rust-home-hub-plan.md) (revision 9, "the main plan") and the Phase 1–3 plans, whose code this builds on. Covers Phase 4 only (main plan §4.4 and §6). Drafted 2026-11-11. The work is cut into small, parallel chunks, each one a Sonnet subagent can finish on its own. Status: drafted, not started. See §15.*

---

## 1. What Phase 4 delivers

Main plan §6: *"`deco` plugin over the Deco's local API (§4.4): per-person `device_tracker`s, `adult_home`, a 'who's home' page in the web UI and `lar presence`; `presence_lan` only as a fallback."* Exit: *"Presence matches reality for each adult leaving and returning once; the UI shows who is in the house."*

In one line: Lar logs in to the TP-Link Deco main unit on the home network, reads which devices are connected every 30 seconds, and turns that into a home/away state for Jim, Stacy and Halmi, an "adult is home" sensor, a "who's home" page and a `lar presence` command.

### 1.1 What "done" means

- `device_tracker.jim`, `device_tracker.stacy` and `device_tracker.halmi` each went from `home` to `not_home` and back once, matching when that person really left and came home (§11 step 6).
- `binary_sensor.adult_home` followed them.
- `/ui/presence` and `lar presence` show who is home, and the full list of connected devices with the Deco each one is on.
- A wrong password never locks the owner account: Lar stops after one rejected login (D47).
- Lar's footprint with the real Deco connected is measured and inside main plan §3 and the per-PR ratchet.
- **No week-long watching.** Jim dropped long-term checks after Phase 3 (2026-11-10). The phase closes once the one-time checks in §12 pass.

### 1.2 Decisions this plan makes

Numbering continues from the Phase 3 plan's D28–D43. Wave 4 writes them back into the main plan.

| # | Decision | Why |
|---|---|---|
| D44 | **Only the current Deco login protocol, over plain HTTP.** No legacy "outer session" (Deco S7-style firmware), no HTTPS. | Jim's main Deco (192.168.68.1) answered `login?form=keys` and `login?form=auth` over plain HTTP on 2026-11-11 (§2.1). The legacy path and TLS with self-signed certificates would add code nobody here needs. |
| D45 | **New crates: `rsa` 0.10, `aes` 0.9, `cbc` 0.2, `md-5` 0.11** (RustCrypto, MIT/Apache-2.0), with default features off where possible, plus `rand_core` at the version `rsa` already uses. Base64 and URL-encoding are written by hand. | The Deco needs RSA PKCS#1 v1.5 encryption, AES-128-CBC and MD5; `ring` has none of the three. `rsa` 0.10 moved to `crypto-bigint` and is **patched** for RUSTSEC-2023-0071 (Marvin), so `deny.toml` needs no exception. This replaces the main plan's note about a `deny.toml` exception. Base64 and form encoding are ~80 lines each and not worth a crate. |
| D46 | **One long-lived Deco session.** Lar logs in at startup and again only when the Deco rejects the session (error `-5002`, HTTP 401 or 403). It logs out on a clean shutdown. If it has to log in again more than 3 times within 10 minutes, it waits before the next login: 1 minute, doubling to 15 minutes. | Every owner login ends the owner's other sessions (tplink_deco README). Logging in every poll would keep kicking the Deco app or a browser. The backoff stops a login fight if something else keeps taking the session. |
| D47 | **A rejected password stops all logins** until the plugin restarts (config saved or Lar restarted). Health is `Down("the Deco rejected the owner password (N attempts left)")`. `run` does **not** return an error for this, because the supervisor would restart it and log in again. | The Deco counts failed logins (`attemptsAllowed`) and can lock the owner out of the Deco app too. |
| D48 | **Polling:** `client_list` for each Deco unit every `poll_interval_secs` (default 30). `device_list` (the Deco units themselves) at startup and every `device_list_interval_secs` (default 600). If every per-unit `client_list` fails, one `client_list` for `"default"` (all clients, without the unit) stands in. Requests are sent one at a time on the one session. | Per-unit queries say which Deco a device is on. tplink_deco notes that `device_list` can briefly disturb the wireless backhaul on some models, so it is asked rarely. |
| D49 | **Presence rule.** A person is `home` as soon as one of their MACs is in a successful poll and online. They are `not_home` once a successful poll finds none of their MACs and they were last seen `consider_home_secs` (default 600) before that poll. The rule is always evaluated **at the time of the last successful poll**, never at "now", so an outage can never turn `home` into `not_home`. When no poll has succeeded for `outage_secs` (default 600), every tracker becomes `unavailable`. A person never seen since the plugin started, with no saved last-seen time, is `unknown` until `consider_home_secs` after the first successful poll, then `not_home`. | iPhones drop Wi-Fi while asleep, so absence needs a grace period. Phase 1's D4 and Phase 2's D18 lesson: an unknown must never look like an answer. "Away" is only ever concluded from a poll that worked. |
| D50 | **Restarts keep presence.** Each person's last-seen time, MAC, IP, Deco and connection are saved with `kv_put_json("presence", …)` whenever the set of people seen changes, and on cancellation. Nothing is published before the first successful poll, so the states restored from `lar.db` stay until then. | Phase 3 found that publishing before the first real answer leaves gaps in history at every restart (Dyson, Home Connect). A restart during the grace period must not reset it. |
| D51 | **`adult_home`:** among people with `adult: true` (the default): `on` if any is `home`; `off` if all are `not_home`; otherwise `unavailable` if any is `unavailable`, else `unknown`. | Same rule as D49: "nobody home" is only said when it is known. |
| D52 | **Entities:** a `device_tracker.<slug of name>` per person; `binary_sensor.adult_home`; `sensor.deco_clients_online` (count, `state_class: measurement`). Attributes change only when something real changes (roaming to another Deco, a new IP, leaving): no speeds, no per-poll timestamps. | Every attribute change is a write to `lar.db`. Attributes that changed every 30 s would write constantly. |
| D53 | **The full client list is not an attribute.** It is the response of the service action `deco.clients`, served from the last poll. The UI page and `lar presence --clients` use it. `deco.refresh` polls at once. | A list of 40 devices as an attribute would be stored in `lar.db` on every change, for no use. |
| D54 | **MACs are normalised** to lowercase with colons (`aa:bb:cc:dd:ee:ff`). The config accepts any case and `:` or `-`. A person can have several MACs (`macs:`, for example a phone and a watch); any one being online counts. | The Deco reports MACs as `AA-BB-CC-DD-EE-FF`; people copy them from many places. |
| D55 | **Credentials:** host and owner password in `plugins/deco.yaml`, the password as `!secret deco_password`. Username `admin` (the Deco's only local user; an advanced setting). No import from HA: its VM is off. The web UI edits the file as text (it has a list of people). | The settings form can't draw a list, as with the Dysons (Phase 2 D21). |
| D56 | **Randomness goes through a small `Random` trait** (`fill(&mut [u8])`): `SystemRandom` uses `ring`; tests use a fixed byte stream. | PKCS#1 v1.5 padding and the AES key are random. A fixed stream makes the crypto tests exact byte comparisons. |
| D57 | **History needs no new code.** Trackers and `adult_home` are text entities (rows on state changes); `sensor.deco_clients_online` is numeric with statistics, by Phase 3's D31. | The recorder already handles any entity. |

### 1.3 Out of scope

The legacy Deco session and HTTPS (D44), per-Deco entities (Wi-Fi, internet status, CPU), rebooting Decos, guest-network handling beyond showing the `interface`, `presence_lan` (only if L1 finds the Deco login doesn't work, as a separate small plan), import from HA, mDNS, a "pick this device" button in the UI (Jim picks MACs from the list and edits the file), and every automation that uses presence: the home/away thermostat is Phase 5, and switching on Midnight tasks' "adult is home" condition is Jim's later call.

---

## 2. Findings (2026-11-11)

### 2.1 Jim's Deco, probed without a password

From Claude's shell on the Mac (the default gateway is 192.168.68.1):

- `POST http://192.168.68.1/cgi-bin/luci/;stok=/login?form=keys` with `{"operation":"read"}` → HTTP 200, `{"result":{"username":"","password":["D1E7…BFD","010001"]},"error_code":0}`. That is a **1024-bit** RSA key (128 bytes, so 117-byte plaintext chunks) with exponent 65537. The current protocol, not the legacy one (which answers 401 here).
- `POST …;stok=/login?form=auth` with `{"operation":"read"}` → `{"result":{"key":["E528…BA53","010001"],"seq":138227422},"error_code":0}`. A **512-bit** signing key (64 bytes, 53-byte chunks) and the sequence number.
- HTTPS answers the same, but plain HTTP works with no redirect (D44).
- The web UI's static files are dated 2026-07-17, so the firmware is recent.
- **L0 (2026-11-11, from Jim's Deco app):** four units, a mixed mesh.

  | Name | Role | Model | Firmware | Backhaul | IP |
  |---|---|---|---|---|---|
  | Hallway | main | BE63 | 1.3.5 Build 26071712 Rel. 18941 | n/a | 192.168.68.1 |
  | Family Room | satellite | BE63 | 1.3.5 Build 26071712 Rel. 18941 | Ethernet to Hallway | 192.168.71.250 |
  | Laundry | satellite | XE75 | 1.5.0 Build 20260603 Rel. 14401 | wireless to Hallway (2.4/6/5 GHz) | 192.168.71.248 |
  | Back Yard | satellite | X20-Outdoor | 1.3.1 Build 20251030 Rel. 41614 | wireless to Hallway (2.4/5 GHz) | 192.168.71.249 |

  Satellites sit on 192.168.71.x while the main unit is 192.168.68.1, so the LAN is wider than a /24; Lar only talks to the main unit. The app shows unit MACs with dashes in upper case (`60-83-E7-72-B4-08`). `deco_password` is in `secrets.yaml` (mode 0600), typed by Jim.
- Nothing else logs in to the Deco locally (L0 step 4). Jim uses the Deco app on his phone, signed in as the owner.
- **L1 (2026-11-11, one run of `login_live`):** the owner password logs in locally over plain HTTP on the first try (one login, `sysauth` cookie set). `device_list` returned the four units with `role` `master`/`slave`, MACs as `AA-BB-…` (dashes, upper case), and `nickname` sometimes a plain name (`Hallway`, `Laundry`) rather than a preset key (`family_room`, `back_yard`). `connection_type` on a unit is a list (`band2_4`, `band5`, `band6`, `band5_1`).
  - `client_list` for each unit and for `default` all answered. **Every list repeats the same 121 remembered offline devices** (`online: false`, `ip: ""`, `connection_type: "undefined"`); only the online ones (16 + 11 + 6 + 3 = 36, equal to `default`'s 36) are split between units. So an offline client is on no unit, and the UI counts online devices only.
  - Client values seen: `online` is always a JSON boolean; `connection_type` `wired`, `band2_4`, `band5`, `band6`, `undefined`; `interface` `main`, `mlo` (Wi-Fi 7 multi-link), `iot`; MACs `AA-BB-…`.
  - Each `client_list` took about 3.4 s on the Deco (`default`: 66 kB of JSON), so one poll of four units is about 14 s. D48 is kept; the poll interval stays 30 s.
  - The anonymised answers are `plugins/deco/tests/fixtures/real_device_list.json` and `real_client_list.json` (only the fields Lar reads; names, MACs and IPs replaced). The scratch copies were deleted.
- Jim's Deco app was unaffected by L1's login: the app signs in with a different TP-Link account (a manager, not the owner Lar uses), so Lar's owner session and the app don't compete. Whether an *owner* app sign-in would end Lar's session is untested; D46's re-login and backoff cover it.

### 2.2 The protocol

Read from the community `tplink_deco` HA integration (`amosyuen/ha-tplink-deco`, MIT; read for the protocol only, no code copied). Names below are its field names.

**Login** (all `POST`, header `Content-Type: application/json`):
1. `{host}/cgi-bin/luci/;stok=/login?form=keys`, body `{"operation":"read"}` in plain JSON → `result.password = [n_hex, e_hex]`, the password key.
2. `{host}/cgi-bin/luci/;stok=/login?form=auth`, body `{"operation":"read"}` → `result.key = [n_hex, e_hex]` (the signing key) and `result.seq` (an integer).
3. Make an AES key and an IV: each a random 16-digit decimal number with no leading zero (10^15 ≤ x < 10^16). Their **ASCII digits** are the 16-byte AES-128 key and IV.
4. `{host}/cgi-bin/luci/;stok=/login?form=login`, with the payload `{"params":{"password":"<rsa(password key, password)>"},"operation":"login"}`, encoded as every request is (below).
5. The decrypted answer: `error_code` 0 and `result.stok`; the response's `Set-Cookie` holds `sysauth=<hex>`. A login `error_code` of `-5002` means a wrong password; `result.attemptsAllowed` says how many tries are left. HTTP 403 on login means another owner session is holding on (tplink_deco calls it "logged in with an admin account on another device").

**RSA (`rsa(key, bytes)`):** PKCS#1 v1.5 encryption, with the plaintext cut into chunks of (key bytes − 11); each chunk's ciphertext is written as hex (lowercase, zero-padded to the key length), and the hex strings are joined.

**Every other request:**
1. `data` = base64(AES-128-CBC with PKCS#7 padding of the payload as compact JSON, `{"a":1}` with no spaces).
2. `h` = lowercase hex MD5 of `username + password` (`"admin" + password`).
3. `sign` = rsa(signing key, `k=<aes key digits>&i=<iv digits>&h=<h>&s=<seq + len(data)>`), where `len(data)` is the base64 text's length **before** URL-encoding, and `seq` is the value from step 2 (it never changes within a session).
4. Body: `sign=<sign>&data=<data URL-encoded as Python's quote_plus does>`. The `Content-Type` stays `application/json`.
5. URL: `{host}/cgi-bin/luci/;stok=<stok>/admin/<section>?form=<form>`, with the cookie `sysauth=<hex>`.

**Responses:** JSON `{"data":"<base64>"}`, or an object with `error_code` when something failed before encryption. Decrypt: base64 → AES-CBC → strip PKCS#7 → JSON. The decrypted object has `error_code` (0 on success) and `result`.

**Session expiry:** `error_code` `-5002` (top level or decrypted) on a non-login request, HTTP 401 or 403, or an empty `data` string. Log in again once and retry once (D46).

**Requests Lar sends:**

| What | Section, form | Payload | Answer |
|---|---|---|---|
| Deco units | `admin/device`, `device_list` | `{"operation":"read"}` | `result.device_list[]`: `mac`, `device_ip`, `role` (`"master"` or other), `nickname`, `custom_nickname` (base64), `device_model`, `hardware_ver`, `software_ver`, `inet_status`, `group_status` |
| Clients of one unit | `admin/client`, `client_list` | `{"operation":"read","params":{"device_mac":"<unit mac or default>"}}` | `result.client_list[]`: `mac`, `name` (base64), `ip`, `online`, `connection_type`, `interface`, `up_speed`, `down_speed` |
| Log out | `admin/system`, `logout` | `{"operation":"logout"}` | ignored |

**Names** are base64 of UTF-8. If decoding fails, the raw string is the name. A decoded name like `<Error Decoding X>` becomes `X`. `nickname` without `custom_nickname` is a preset key such as `living_room`; show it as "Living room".

**Not confirmed until L1:** the exact `connection_type` strings (tplink_deco suggests `wired`, `band2_4`, `band5`, `band6`), the MAC format in answers, and whether `online` is always present. PA's parser takes unknown values as they come (§5.4).

### 2.3 Phase 1–3 facts that shape this plan

- A plugin is an `Integration` (`crates/lar-plugin-api/src/integration.rs`): `setup` declares entities and actions without waiting on the network; `run` is restarted with backoff if it returns `Err`; `call` serves actions. `plugins/dyson/src/lib.rs` is the closest example.
- `Ctx` gives `publish`, `kv_get_json`/`kv_put_json`, `set_health`, `http()` (a shared `reqwest::Client`, no cookie store), `now()` and `cancelled()`.
- Health: Phase 1's monitor alerts when a plugin stays `Down` for `plugin_down_after` (10 min). `Degraded` doesn't alert.
- States restored from `lar.db` stay until the plugin publishes (D50).
- `lar call` already prints an action's response (`?return_response`), so `deco.clients` works from the CLI before CL lands.
- `lar states`' tests run the CLI against `lar_api::router` with `FakeHub` on a loopback port (`crates/lar/tests/states.rs`); CL copies that.
- macOS Local Network privacy: without permission, the service gets "No route to host" for LAN devices (Phase 3 wave 5). The Deco is a LAN device. Since 2026-11-11 the service runs from `~/Applications/Lar.app`, and the permission survives upgrades; see `docs/running-on-macos.md`.
- The HA VM is off, so the Mac has more free memory than in Phases 2 and 3.

---

## 3. How the work is split

### 3.1 Waves

```
Wave 0   F0   contracts + skeletons: deco plugin, mock-deco, CLI and UI stubs, new crates   (one agent)
         L0   with Jim: Deco model and firmware, owner password into secrets.yaml, phones on fixed addresses
         │
Wave 1   batch A: CR crypto · MK mock Deco · PA parsing answers · PS presence rules
(6)      batch B: UI "who's home" page · CL `lar presence`
         │
Wave 2   SE the Deco session (needs CR, MK) · PL the plugin (needs PA, PS; uses FakeApi)
(2)
         │
Wave 3   E  end to end, CI, footprint (needs everything)
         L1 with Jim: first real login, real answers saved as anonymised fixtures (needs SE)
         │
Wave 4   going live with Jim: config, service upgrade, one leave-and-return per adult
```

Critical path: F0 → CR → SE → E → live. MK runs beside CR, and PL beside SE.

### 3.2 Why this split works

As in Phases 1–3: contracts are frozen first, every file has exactly one owner, every boundary has a fake, and every judgment call is decided in the card.

- **The pure parts are split from the I/O.** CR (bytes), PA (JSON to types) and PS (presence rules over time) touch no socket and no clock, so they run in wave 1 with exact expected values.
- **`DecoApi` is the seam** between the plugin and the network. PL tests the whole plugin against `FakeApi` (scripted answers, F0 writes it), so it doesn't wait for SE. SE tests the session against `mock-deco`, so it doesn't wait for PL.
- **`mock-deco` is written independently of the plugin's crypto.** It uses the RSA private keys and the `aes`/`cbc`/`md-5` crates directly, with its own base64. It checks every request's signature the way the real Deco must: `k`, `i`, `h` and `s`. A misreading of the protocol in CR then fails SE's tests instead of being mirrored by the mock. L1 checks both against the real Deco.
- **The fakes:** `FakeApi` (PL), `mock-deco` (SE, E), `FakeBackend` from `lar-plugin-api::testing` (PL), `FakeHub` (UI, CL), `FixedRandom` (CR, SE).

### 3.3 Orchestrator checklist

Same as Phase 3 §3.3, with these changes:
- Each chunk is an `Agent` call with `model: sonnet` and `isolation: worktree`. Its prompt is **§4 + §5 + its card**. Agents may read the main plan, this plan's §1–§2, and the Phase 1–3 plans for background.
- Worktree agents start from the session's starting commit, so each brief begins with `git merge --ff-only main`.
- **At most 4 agents at once while the HA VM is off; 3 if it is running again.**
- **Each agent gets its own target directory:** `CARGO_TARGET_DIR=/Users/jimhe/.cache/lar-target-<card>`. After merging a card, delete it. Run `df -h ~` before each batch and keep 15 GB free.
- Review every diff against its card before merging. Send fixes back to the **same** agent with `SendMessage`.
- After each merge batch, run §4 rule 8 for the whole workspace (`--workspace` in place of `-p`) with the orchestrator's own target directory, plus `cargo deny check`.
- A chunk that needs a contract change stops and reports. The orchestrator decides, edits the contract on `main`, and tells affected agents to rebase.
- **Nothing restarts the live service before wave 4.** No card touches the Dyson, Home Connect, LG or ntfy plugins, the automation engine or `lar-history`.
- **No agent talks to the real Deco.** Only the orchestrator does, in L1 and wave 4. Every real-device test is `#[ignore]` and named `*_live`.

### 3.4 Cargo.lock

F0 adds the new workspace crates and the four external crates from D45 (and `rand_core` if it isn't already a direct dependency of something). No other chunk adds a crate. If a merge conflicts on `Cargo.lock`, take `main`'s and run `cargo check --workspace`.

---

## 4. Rules for every chunk (paste into every brief)

1. **Read first:** main plan §1, §3, §4.4 and §5; this plan's §1, §2, §5 and your card. Before using a crate, read its docs.rs page for the pinned version (rsa 0.10, aes 0.9, cbc 0.2, md-5 0.11, axum 0.8, minijinja 3, schemars 1, serde-saphyr 2, jiff 0.2, tokio 1.54 may be newer than you remember). For the Deco protocol, §2.2 is the reference.
2. **Stay in your files.** Edit only the files your card says you own. If you need a change anywhere else, especially to a §5 contract, don't make it. Finish what you can, and put a "contract change request" with the exact diff in your report.
3. **No new dependencies** beyond `[workspace.dependencies]`.
4. **Lar runs on tokio's single-threaded (`current_thread`) runtime. Never block it:**
   - no file or database I/O on it
   - no `std::thread::sleep`
   - no CPU-heavy work (one RSA encryption of a few hundred bytes is fine; generating keys is not, so keys are fixed constants)
   - never hold a `std::sync` lock across `.await`

   Every long-running loop also waits on cancellation and exits within 1 s of it.
5. **Errors:** no `unwrap()`/`expect()` outside tests, unless a comment says why it can't fail. No `unsafe`. `thiserror` types for the plugin's public errors; `anyhow` only in the binary, the mock and plugin internals.
6. **Secrets never leak.** The owner password, the `stok`, the `sysauth` cookie, the AES key and IV, and the `h` hash never appear in logs, errors, health reasons, traces, `Debug` output or test snapshots. Wrap them in a type with a redacting `Debug`, and write a test that proves it. Device names, MACs and IPs of household devices are logged only at `debug`.
7. **Tests are deterministic.**
   - No real network and no real Deco. A test that needs one is `#[ignore]`, named `*_live`, and reads its settings from environment variables (never a password on the command line).
   - Timing logic uses `#[tokio::test(start_paused = true)]` with the `FakeBackend`'s clock where no socket is involved.
   - Socket tests use real time with short timeouts, under 3 s of real waiting each unless your card says otherwise.
   - Never depend on the machine's time zone: pass `America/Los_Angeles` or UTC explicitly.
   - Random bytes come from `FixedRandom` (D56).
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
    - any protocol facts you had to look up, with their source

---

## 5. Contracts (written by F0, frozen once it merges)

Signatures are binding. F0 makes them compile, using `todo!()` where another card owns the body. Pseudocode in `/* … */` shows intent, not exact fields. Every public data type derives `Clone, Debug, PartialEq`, plus `Eq` where it can, except the secret-holding ones, which have hand-written redacting `Debug`.

### 5.1 Workspace changes

| Change | Notes |
|---|---|
| New crates | `plugins/deco` (`lar-plugin-deco`) and `tools/mock-deco` (`mock-deco`, lib + bin). Add both to `members` and to `[workspace.dependencies]` as path dependencies. |
| External crates | `rsa = { version = "0.10", default-features = false, features = ["std"] }` (add a feature only if encryption needs it), `aes = "0.9"`, `cbc = { version = "0.2", features = ["alloc"] }` (or whatever 0.2 needs for `encrypt_padded_vec`), `md-5 = "0.11"`, `rand_core` at the version `rsa` 0.10 uses. Check with `cargo tree -d` that `cipher`, `digest` and `rand_core` each appear once; report any duplicate. |
| `lar-plugin-deco` dependencies | `lar-plugin-api`, `rsa`, `aes`, `cbc`, `md-5`, `rand_core`, `ring`, `reqwest`, `anyhow`, `async-trait`, `jiff`, `schemars`, `serde`, `serde_json`, `thiserror`, `tokio`, `tracing`. Dev: `lar-plugin-api` (`testing`), `mock-deco`, `tokio` (`test-util`, `rt-multi-thread`). |
| `mock-deco` dependencies | `axum`, `rsa`, `aes`, `cbc`, `md-5`, `serde_json`, `tokio`, `tracing`, `anyhow`. No dependency on `lar-plugin-deco`. |
| `lar` | feature `deco = ["dep:lar-plugin-deco"]`, added to `default`; `lar-plugin-deco` optional; `mock-deco` as a dev-dependency. `plugins.rs` gains the `deco` entries. |
| `deny.toml` | No change expected (D45). If `cargo deny check` fails, F0 reports it and stops; it doesn't add exceptions. |

### 5.2 File ownership

```
Cargo.toml                                                                      [F0]
plugins/deco/Cargo.toml                                                         [F0]
plugins/deco/src/config.rs (in full)  tests/schema.rs                           [F0]
plugins/deco/src/lib.rs   (DecoApi, ApiError, Timings, entity ids, skeleton)    [F0]
                          (bodies of Deco and its Integration impl)             [PL]
plugins/deco/src/fake.rs  (FakeApi, in full)                                    [F0]
plugins/deco/src/plugin_tests.rs                                                [PL]
plugins/deco/src/crypto.rs (signatures)                                         [F0]
                          (bodies)  tests/crypto.rs  tests/fixtures/crypto/*    [CR]
plugins/deco/src/model.rs (types and signatures)                                [F0]
                          (bodies)  src/model_tests.rs                          [PA]
plugins/deco/tests/fixtures/device_list.json client_list_*.json                 [PA]
plugins/deco/tests/fixtures/real_*.json                                         [L1, committed by the orchestrator]
plugins/deco/src/presence.rs (types and signatures)                             [F0]
                          (bodies)  src/presence_tests.rs                       [PS]
plugins/deco/src/session.rs (signatures)                                        [F0]
                          (bodies)  tests/session.rs                            [SE]
tools/mock-deco/          Cargo.toml  src/main.rs (in full)  src/keys.rs (in full)  src/lib.rs (signatures)  [F0]
                          src/lib.rs (bodies)  src/server.rs  tests/mock.rs     [MK]
crates/lar/               Cargo.toml  src/main.rs  src/plugins.rs               [F0]
                          src/cli.rs (only the `presence` stub)                 [F0]
                          src/cli.rs (`presence` body and its helpers)  tests/presence_cli.rs  [CL]
                          tests/deco_e2e.rs                                     [E]
crates/lar-api/           src/ui/mod.rs (the route and `mod presence;`)         [F0]
                          src/ui/presence.rs (signature)                        [F0]
                          src/ui/presence.rs (body)  templates/presence.html    [UI]
                          templates/status.html (one link)  tests/ui_presence.rs  [UI]
dev/live-config/plugins/deco.yaml  dev/live-config/secrets.yaml.example         [E]
dev/ci-config/**  .github/workflows/ci.yml  budgets.toml  bench/BASELINE.md     [E]
phase-4-plan.md §2, §15                                                         [the orchestrator]
```

### 5.3 `config.rs` (F0 writes it in full)

```rust
/// The contents of `plugins/deco.yaml`. Doc comments here become the settings form's help text.
#[derive(Clone, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DecoConfig {
    /// The main Deco's address: `192.168.68.1` or `http://192.168.68.1`. Plain HTTP only.
    pub host: String,
    /// The Deco owner's password (the TP-Link ID password the Deco app signs in with).
    #[schemars(extend("writeOnly" = true))]
    pub password: String,
    /// The Deco's local user name. Always `admin` on current firmware.
    #[serde(default = "admin")] #[schemars(extend("x-lar-advanced" = true))]
    pub username: String,
    /// The people Lar tracks.
    #[serde(default)]
    pub people: Vec<PersonConfig>,
    /// Seconds between client polls (1–3600; default 30).
    #[serde(default = "thirty")] pub poll_interval_secs: u64,
    /// Seconds a person must be gone before they are away (0–86400; default 600).
    #[serde(default = "six_hundred")] pub consider_home_secs: u64,
    /// Seconds without a working poll before trackers become unavailable (60–86400; default 600).
    #[serde(default = "six_hundred")] #[schemars(extend("x-lar-advanced" = true))]
    pub outage_secs: u64,
    /// Seconds between reads of the Deco units list (60–86400; default 600).
    #[serde(default = "six_hundred")] #[schemars(extend("x-lar-advanced" = true))]
    pub device_list_interval_secs: u64,
    /// Seconds before one request to the Deco times out (1–60; default 10).
    #[serde(default = "ten")] #[schemars(extend("x-lar-advanced" = true))]
    pub request_timeout_secs: u64,
}

/// One tracked person.
#[derive(Clone, Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PersonConfig {
    /// What Lar calls them. The entity id comes from it: "Jim" gives `device_tracker.jim`.
    pub name: String,
    /// Their devices' Wi-Fi MAC addresses, in any case, with `:` or `-`.
    pub macs: Vec<String>,
    /// Whether they count for `binary_sensor.adult_home`.
    #[serde(default = "yes")] pub adult: bool,
}

/// Checks ranges, normalises `host` to `http://…` with no trailing slash (rejects `https://`
/// and any path), normalises every MAC (D54), and rejects: no people with an empty `macs`,
/// two people with the same slug, the same MAC under two people, a slug of `adult_home`.
/// Messages name the field: "people[1].macs[0]: `aa:bb` is not a MAC address".
pub fn validate(cfg: &mut DecoConfig) -> Result<(), PluginError>;
```

`DecoConfig`'s `Debug` prints `password: "<redacted>"`. An empty `people` list is valid: Lar then shows only the client list, which is how Jim finds the MACs (wave 4 step 3).

### 5.4 `model.rs` (F0: types and signatures; PA: bodies)

```rust
/// A MAC address; displays as lowercase with colons.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize)]
pub struct Mac(pub [u8; 6]);
impl Mac { pub fn parse(s: &str) -> Option<Mac>; }   // 12 hex digits, separators `:` or `-` or none, any case
impl fmt::Display for Mac { /* aa:bb:cc:dd:ee:ff */ }

/// How a client is connected.
pub enum Connection { Wired, Band2_4, Band5, Band6, Other(String) }
impl Connection {
    pub fn parse(s: &str) -> Connection;               // "wired", "band2_4", "band5", "band6"; anything else is Other(s)
    pub fn label(&self) -> String;                      // "wired", "2.4 GHz", "5 GHz", "6 GHz", or the raw text
}

/// One Deco unit.
pub struct DecoUnit { pub mac: Mac, pub name: String, pub ip: Option<String>, pub main: bool,
                      pub model: String, pub hardware: String, pub firmware: String }

/// One connected device, as the Deco reports it.
pub struct Client { pub mac: Mac, pub name: String, pub ip: Option<String>, pub online: bool,
                    pub connection: Connection, pub interface: String, pub unit: Option<Mac> }

#[derive(Debug, thiserror::Error, PartialEq)]
pub enum ModelError { #[error("{0}")] Shape(String) }

/// `result` of `device_list`. A unit without a valid `mac` is skipped (logged at debug).
pub fn parse_units(result: &serde_json::Value) -> Result<Vec<DecoUnit>, ModelError>;
/// `result` of `client_list`; `unit` is the Deco it was asked for (`None` for "default").
pub fn parse_clients(result: &serde_json::Value, unit: Option<Mac>) -> Result<Vec<Client>, ModelError>;
/// base64 → UTF-8, with the fallbacks in §2.2.
pub fn decode_name(raw: &str) -> String;
/// "living_room" → "Living room".
pub fn preset_name(key: &str) -> String;
```

### 5.5 `presence.rs` (F0: types and signatures; PS: bodies)

```rust
/// A tracker's state, as published.
pub enum Where { Home, NotHome, Unknown, Unavailable }
impl Where { pub fn as_str(&self) -> &'static str; }  // "home", "not_home", "unknown", "unavailable"

/// What is known about one person, saved in kv (D50).
#[derive(Serialize, Deserialize)]
pub struct Seen { pub last_seen: jiff::Timestamp, pub mac: Mac, pub ip: Option<String>,
                  pub unit: Option<String>, pub connection: Option<String> }

/// The kv value under key "presence": person slug → Seen.
pub type Saved = BTreeMap<String, Seen>;

/// One person's published view.
pub struct Tracker { pub slug: String, pub name: String, pub adult: bool,
                     pub state: Where, pub seen: Option<Seen>,
                     /// Set only while `NotHome`: when they were last seen.
                     pub away_since: Option<jiff::Timestamp> }

/// Everything the plugin publishes from presence.
pub struct Snapshot { pub trackers: Vec<Tracker>, pub adult_home: Where /* Home=on, NotHome=off */,
                      pub online: Option<usize> /* None: unavailable */ }

/// The rules of D49–D51, with no clock and no I/O: every method gets the time.
pub struct Presence { /* people, durations, saved, first_ok, last_ok, latest poll */ }

impl Presence {
    pub fn new(people: &[PersonConfig], consider_home: Duration, outage: Duration, saved: Saved) -> Self;
    /// A successful poll at `at` with these clients (all units together, already de-duplicated).
    /// `unit_names` maps a unit's MAC to its display name.
    pub fn observe(&mut self, at: jiff::Timestamp, clients: &[Client], unit_names: &BTreeMap<Mac, String>);
    /// The state at `now`.
    pub fn snapshot(&self, now: jiff::Timestamp) -> Snapshot;
    /// What to save; `changed` is true when the set of people seen in the last poll changed
    /// since the previous call to `take_saved`.
    pub fn take_saved(&mut self) -> (Saved, bool);
    /// Whether anything has been observed yet (nothing is published before, D50).
    pub fn has_observed(&self) -> bool;
}
```

A MAC that appears under two units in one poll counts once; the client from the unit listed first in `unit_names` order wins (deterministic). Clients with `online: false` are not "seen".

### 5.6 `crypto.rs` (F0: signatures; CR: bodies)

```rust
/// A source of random bytes (D56).
pub trait Random: Send { fn fill(&mut self, buf: &mut [u8]); }
/// `ring::rand::SystemRandom`.
pub struct SystemRandom;
/// Repeats a fixed byte sequence; for tests.
pub struct FixedRandom { /* bytes, position */ }
impl FixedRandom { pub fn new(bytes: Vec<u8>) -> Self; }

#[derive(Debug, thiserror::Error, PartialEq)]
pub enum CryptoError { #[error("bad RSA key: {0}")] Key(String), #[error("bad base64")] Base64,
                       #[error("decryption failed")] Decrypt }

/// An RSA public key from the Deco's hex `[n, e]`.
pub struct RsaKey { /* rsa::RsaPublicKey, byte length */ }
impl RsaKey {
    pub fn from_hex(n: &str, e: &str) -> Result<RsaKey, CryptoError>;
    pub fn len(&self) -> usize;                                     // bytes: 128 or 64 for Jim's Deco
    /// §2.2's chunked PKCS#1 v1.5 encryption, as concatenated lowercase hex.
    pub fn encrypt_hex(&self, plain: &[u8], rng: &mut dyn Random) -> Result<String, CryptoError>;
}

/// The session's AES key and IV: 16 ASCII digits each.
pub struct AesKeys { /* key: [u8; 16], iv: [u8; 16] */ }        // Debug: "AesKeys(<redacted>)"
impl AesKeys {
    pub fn generate(rng: &mut dyn Random) -> AesKeys;              // each in 10^15..10^16
    pub fn from_digits(key: &str, iv: &str) -> Result<AesKeys, CryptoError>;
    pub fn key_digits(&self) -> &str;
    pub fn iv_digits(&self) -> &str;
    pub fn encrypt_b64(&self, plain: &[u8]) -> String;              // AES-128-CBC, PKCS#7, base64
    pub fn decrypt_b64(&self, b64: &str) -> Result<Vec<u8>, CryptoError>;
}

pub fn md5_hex(data: &[u8]) -> String;
pub fn b64_encode(data: &[u8]) -> String;                           // standard alphabet, with padding
pub fn b64_decode(s: &str) -> Result<Vec<u8>, CryptoError>;          // standard alphabet; ignores no characters
/// Python's `urllib.parse.quote_plus`: keep `A-Za-z0-9_.-~`, space → `+`, everything else %XX (upper hex).
pub fn quote_plus(s: &str) -> String;
/// `k=<key>&i=<iv>&h=<h>&s=<seq + data_len>`.
pub fn sign_text(keys: &AesKeys, h: &str, seq: u64, data_len: usize) -> String;
```

### 5.7 `lib.rs` (F0: everything but the `Deco` bodies)

```rust
pub mod config; pub mod crypto; pub mod model; pub mod presence; pub mod session;
#[doc(hidden)] pub mod fake;
pub use config::{DecoConfig, PersonConfig, validate};

/// The service actions.
pub const ACTIONS: &[&str] = &["clients", "refresh"];
/// Fixed entity ids besides the trackers.
pub const ADULT_HOME: &str = "binary_sensor.adult_home";
pub const ONLINE: &str = "sensor.deco_clients_online";

/// Why a request to the Deco failed.
#[derive(Clone, Debug, thiserror::Error, PartialEq)]
pub enum ApiError {
    /// D47: never retried.
    #[error("the Deco rejected the owner password ({} attempts left)", .attempts_left.map_or("unknown".into(), |n| n.to_string()))]
    WrongPassword { attempts_left: Option<u32> },
    /// D46: waiting before the next login, because sessions keep being taken.
    #[error("another owner login keeps taking the Deco session; next try in {0}s")]
    LoginBackoff(u64),
    #[error("the Deco did not answer: {0}")] Unreachable(String),
    #[error("the Deco answered something unexpected: {0}")] Protocol(String),
}

/// The plugin's view of the Deco; `session::HttpDeco` is the real one, `fake::FakeApi` the test one.
#[async_trait]
pub trait DecoApi: Send + Sync + 'static {
    async fn units(&self) -> Result<Vec<model::DecoUnit>, ApiError>;
    /// `None` asks for "default" (every client, without the unit).
    async fn clients(&self, unit: Option<model::Mac>) -> Result<Vec<model::Client>, ApiError>;
    /// Best effort, within 2 s.
    async fn logout(&self);
}

/// Timings that tests shorten; `None` uses the config's value.
#[derive(Clone, Copy, Debug, Default)]
pub struct Timings { pub poll: Option<Duration>, pub consider_home: Option<Duration>,
                     pub outage: Option<Duration>, pub units: Option<Duration>,
                     pub refresh_wait: Option<Duration> /* default 10 s */ }

/// The Deco plugin.
#[derive(Default)]
pub struct Deco { /* inner: Option<Arc<Inner>>, timings, api_override */ }
impl Deco {
    #[doc(hidden)] pub fn with_test_api(api: Arc<dyn DecoApi>, t: Timings) -> Self;
}
#[async_trait] impl Integration for Deco { /* domain "deco"; bodies: PL */ }
```

`fake.rs` (F0 in full): `FakeApi` with `script_units(Result<…>)`, `script_clients(Option<Mac>, Result<…>)` (the answer repeats until changed), `calls() -> Vec<String>` ("units", "clients aa:…", "clients default", "logout"), and `fail_all(ApiError)` / `heal()`.

### 5.8 `session.rs` (F0: signatures; SE: bodies)

```rust
/// Settings the session needs; `Debug` redacts the password.
pub struct SessionConfig { pub base: String /* http://host */, pub username: String,
                           pub password: String, pub timeout: Duration }
/// D46's login backoff; tests shorten it.
#[derive(Clone, Copy, Debug)]
pub struct LoginLimits { pub window: Duration /* 10 min */, pub max_logins: u32 /* 3 */,
                         pub first_wait: Duration /* 60 s */, pub max_wait: Duration /* 15 min */ }
impl Default for LoginLimits { /* the values above */ }

/// The real Deco over HTTP.
pub struct HttpDeco { /* client, cfg, limits, tokio::sync::Mutex<State>, Mutex<Box<dyn Random>> */ }
impl HttpDeco {
    pub fn new(http: reqwest::Client, cfg: SessionConfig, limits: LoginLimits, rng: Box<dyn Random>) -> Self;
    /// How many logins this session has sent (for tests and the status page).
    pub fn logins(&self) -> u32;
}
#[async_trait] impl DecoApi for HttpDeco { /* SE */ }
```

### 5.9 `mock-deco` (F0: `main.rs` and `keys.rs` in full, `lib.rs` signatures; MK: bodies)

`keys.rs`: two fixed RSA private keys as hex constants (`n`, `e`, `d`, `p`, `q`): a 1024-bit password key and a 512-bit signing key, made once by F0 with `/usr/bin/openssl genrsa` and read out with `openssl rsa -text -noout`. Comment says they are test keys and why they are fixed (no key generation at test time, rule 4).

```rust
/// A mock client the Deco reports.
#[derive(Clone, Debug)]
pub struct MockClient { pub mac: String /* as the Deco writes it: "AA-BB-…" */, pub name: String /* plain; the mock base64s it */,
                        pub ip: String, pub online: bool, pub connection_type: String, pub interface: String }
/// A mock Deco unit.
#[derive(Clone, Debug)]
pub struct MockUnit { pub mac: String, pub nickname: String, pub custom_nickname: Option<String>, pub ip: String,
                      pub main: bool, pub model: String }

/// What a test can make the mock do next.
pub enum Fault { Http(u16), SessionExpired /* -5002 */, EmptyData, Hang /* never answers */, Garbage }

pub struct MockDeco { /* … */ }
impl MockDeco {
    /// Listens on 127.0.0.1:0 with this owner password and `attempts` allowed logins.
    pub async fn start(password: &str, attempts: u32) -> anyhow::Result<MockDeco>;
    pub fn base(&self) -> String;                                  // "http://127.0.0.1:PORT"
    pub fn set_units(&self, units: Vec<MockUnit>);
    pub fn set_clients(&self, unit_mac: &str, clients: Vec<MockClient>);  // "default" lists all
    pub fn fail_next(&self, n: usize, fault: Fault);               // the next n admin requests
    /// Ends the current session, as another owner login would.
    pub fn kick(&self);
    pub fn logins(&self) -> u32;                                   // login attempts, right or wrong
    pub fn requests(&self) -> Vec<String>;                          // "keys", "auth", "login", "device_list", "client_list aa-…", "logout"
    /// Every signature problem found ("s was 123, expected 456"); tests assert it's empty.
    pub fn sign_errors(&self) -> Vec<String>;
    pub async fn stop(self);
}
```

`main.rs`: `mock-deco --port N --password-env VAR --state FILE.json` (units and clients from a JSON file in the shape of `set_units`/`set_clients`), printing `LISTENING <port>`; used by E and CI.

### 5.10 The UI page and the CLI (F0: stubs; UI and CL: bodies)

- `GET /ui/presence` → `ui::presence::page(State, Session) -> Response`. F0 adds the route and a stub page that says "not built yet".
- `lar presence [--clients] [--json]` with `ClientArgs`, like `lar states`. F0 adds the clap definition and a stub that exits 1.

The `deco.clients` response (PL produces it; UI and CL read it):

```json
{
  "updated": "2026-11-11T23:40:00Z",
  "units":   [{"mac": "…", "name": "Living room", "ip": "192.168.68.1", "main": true, "model": "X55", "firmware": "1.2.3"}],
  "clients": [{"mac": "aa:bb:…", "name": "Jim's iPhone", "ip": "192.168.68.20", "unit": "Living room",
               "connection": "5 GHz", "interface": "main", "online": true, "person": "Jim"}]
}
```

Clients are sorted by unit name, then client name, then MAC. `person` is `null` for untracked devices. Before the first successful poll: `{"updated": null, "units": [], "clients": []}`.

Entity shapes (PL publishes them; UI and CL read them):

| Entity | State | Attributes |
|---|---|---|
| `device_tracker.<slug>` | `home`, `not_home`, `unknown`, `unavailable` | `friendly_name`, `source_type: "router"`, `mac`, `ip`, `host_name` (the client's name), `deco` (unit name), `connection`, `away_since` (RFC 3339, only when `not_home`) |
| `binary_sensor.adult_home` | `on`, `off`, `unknown`, `unavailable` | `friendly_name: "Adult home"`, `device_class: "presence"`, `people_home` (names, sorted) |
| `sensor.deco_clients_online` | an integer, or `unavailable` | `friendly_name: "Devices online"`, `state_class: "measurement"`, `icon: "mdi:lan-connect"` |

---

## 6. Wave 0

### F0: Contracts and skeletons

- **Owns:** the [F0] files in §5.2.
- **Steps:**
  1. The workspace changes in §5.1; `cargo tree -d` for duplicates; `cargo deny check`.
  2. `plugins/deco`: `config.rs` and `fake.rs` in full; `lib.rs` as in §5.7 with `todo!()` in `Deco`'s methods; `crypto.rs`, `model.rs`, `presence.rs` and `session.rs` with their §5 signatures and `todo!()` bodies.
  3. `tools/mock-deco`: `keys.rs` (generate the two keys with `/usr/bin/openssl`; check `p * q == n` in a test with the `rsa` crate's `RsaPrivateKey::from_components` and `validate()`), `main.rs` in full, `lib.rs` signatures.
  4. `crates/lar`: the `deco` feature, `plugins.rs`, the `presence` clap definition and stub.
  5. `crates/lar-api`: the `/ui/presence` route, `mod presence;` and the stub page.
- **Tests:**
  - `tests/schema.rs`: a full example config parses; defaults are as in §5.3; `validate` normalises `192.168.68.1` to `http://192.168.68.1` and `AA-BB-CC-DD-EE-FF` to `aa:bb:cc:dd:ee:ff`; it rejects `https://…`, a path, `poll_interval_secs: 0`, an empty `macs`, two "Jim"s, one MAC under two people, a person named "Adult home", and an unknown key; error texts name the field; `format!("{:?}", cfg)` doesn't contain the password.
  - `FakeApi`: a scripted answer comes back and repeats; `calls()` lists every call in order; `fail_all` then `heal`.
  - `mock-deco` keys validate.
  - `lar --help` lists `presence`; `GET /ui/presence` answers 200 with the API token.
- **Done when:** `cargo check --workspace --all-targets --all-features` and `cargo test --workspace --all-features` pass (tests that reach a `todo!()` are `#[ignore = "until card <X>"]`, listed in the report), and `cargo deny check` is clean.
- **Size:** about 700 lines, mostly declarations.

### L0: Live findings (the orchestrator with Jim; runs alongside F0)

No Lar code, nothing restarted.

1. **The Deco.** Jim reads the model and firmware version of each unit in the Deco app (More → System → each Deco). Record them in §2.1.
2. **The password.** Jim adds `deco_password: "…"` to `~/Library/Application Support/Lar/secrets.yaml` himself (mode 0600 stays). Claude never types it. It is the owner's TP-Link ID password.
3. **The phones.** On each adult's iPhone: Settings → Wi-Fi → (i) next to the home network → Private Wi-Fi Address → **Fixed**. Then the phone reconnects with that address. Jim notes which phone is whose; their MACs are picked in wave 4 step 3.
4. **Ask Jim** whether anything else logs in to the Deco locally (a browser tab on the Deco's web page, another integration). HA's VM is off, so HA's Deco integration, if it had one, is not running.

---

## 7. Wave 1 (6 chunks; batch A: CR, MK, PA, PS; batch B: UI, CL)

### CR: The Deco crypto

- **Owns:** `plugins/deco/src/crypto.rs` (bodies), `plugins/deco/tests/crypto.rs`, `plugins/deco/tests/fixtures/crypto/*`.
- **Build:** §5.6. `encrypt_hex` cuts `plain` into chunks of `len() - 11` bytes, encrypts each with `rsa::Pkcs1v15Encrypt` and an adapter from `&mut dyn Random` to the `rand_core` traits `rsa` needs, and writes each ciphertext as `2 * len()` lowercase hex digits. `AesKeys::generate` draws 8 bytes per number: `10^15 + (u64 % (9 * 10^15))`. AES uses `cbc::Encryptor<aes::Aes128>` with PKCS#7. Base64 and `quote_plus` are hand-written.
- **Tests** (`tests/crypto.rs`):
  - MD5: RFC 1321's test suite (`""`, `"a"`, `"abc"`, `"message digest"`, …), and `md5_hex(b"adminpassword")`.
  - Base64: RFC 4648 §10's vectors both ways; invalid input → `Base64`.
  - `quote_plus`: `"a b+c/d=e"` → `"a+b%2Bc%2Fd%3De"`, and a 1,000-character base64 string round-trips through a hand-written decoder in the test.
  - AES: a fixed key `1234567890123456` / IV `6543210987654321` and the plaintext `{"operation":"read"}`. The expected base64 comes from `/usr/bin/openssl enc -aes-128-cbc -K <hex of the ASCII digits> -iv <hex> -base64 -A`; record the exact command in a comment and the output in `tests/fixtures/crypto/aes.txt`. Decrypt round-trips 0-, 15-, 16- and 1,000-byte inputs. A wrong key → `Decrypt` (bad padding), never a panic.
  - `AesKeys::generate` with `FixedRandom`: both numbers have 16 digits and no leading zero, across 1,000 different seeds; `Debug` shows no digits.
  - RSA: with the mock's test keys (copy `n`, `e` and `d` from `tools/mock-deco/src/keys.rs` into the test file; don't depend on the mock crate): encrypt 0, 1, 117, 118 and 300 bytes with the 1024-bit key and 53, 54 and 120 with the 512-bit key; the hex length is `chunks * 2 * len()`; each chunk decrypts with `rsa`'s private key back to the input. With a `FixedRandom`, the output is the same twice, and equals a committed vector (`tests/fixtures/crypto/rsa.txt`) that you checked once with `/usr/bin/openssl pkeyutl -decrypt -inkey <pem>` (write the PEM to the fixture directory; record the commands).
  - `RsaKey::from_hex` with Jim's real public keys from §2.1 (written into the test in full from the probe; they are public keys) gives lengths 128 and 64. Odd hex or `e` = 0 → `Key`.
  - `sign_text` gives exactly `k=1234567890123456&i=6543210987654321&h=<h>&s=138227446` for seq 138227422 and length 24.
- **Size:** about 450 lines.

### MK: The mock Deco

- **Owns:** `tools/mock-deco/src/lib.rs` (bodies), `src/server.rs`, `tests/mock.rs`.
- **Build:** an `axum` server for §2.2's protocol, written from §2.2 alone (don't read `plugins/deco/src/crypto.rs`). Its own base64 and URL decoding.
  - `keys` and `auth` answer as §2.1 shows, with the mock's keys and a `seq` that starts at a fixed 138227422 and is new for every `auth` request (+1000).
  - `login`: parse the form body; decrypt `sign` with the signing private key chunk by chunk (each chunk is `2 * 64` hex digits); parse `k`, `i`, `h`, `s`; check `h` = MD5(`admin` + password) and `s` = seq + the length of `data` after URL-decoding, recording any mismatch in `sign_errors`; decrypt `data` with `k`/`i`; decrypt the password with the password private key. Right password → new random `stok` (32 hex digits) and `Set-Cookie: sysauth=<32 hex>; path=/`, answer `{"error_code":0,"result":{"stok":…}}` encrypted. Wrong → encrypted `{"error_code":-5002,"result":{"attemptsAllowed":N}}`, decreasing; at 0, every login answers HTTP 403.
  - `admin/*`: the path's `stok` and the cookie must match the current session; otherwise encrypted `{"error_code":-5002}`. Check the signature as in login. Then `device_list`, `client_list` (by `device_mac`, unit MACs in the Deco's form; `default` → every unit's clients, without duplicates), `logout` (ends the session).
  - Names are sent base64-encoded (`name`, `custom_nickname`).
  - `kick()` ends the session. `fail_next` applies to `admin/*` requests in order: `Http(n)` → that status with an empty body; `SessionExpired` → top-level `{"error_code":-5002}` in plain JSON; `EmptyData` → `{"data":""}`; `Hang` → never answers; `Garbage` → `{"data":"!!"}`.
- **Tests** (`tests/mock.rs`, using `reqwest` and the `rsa`/`aes`/`cbc`/`md-5` crates directly to act as a client): keys and auth shapes; a full login and `device_list` with a correct signature leaves `sign_errors` empty; a wrong `s` is recorded; the wrong password counts down and then 403; a stale `stok` gets -5002; `kick()` ends the session; each `Fault`; `default` merges units; `main.rs` reads a state file and prints `LISTENING`.
- **Size:** about 600 lines.

### PA: Parsing the Deco's answers

- **Owns:** `plugins/deco/src/model.rs` (bodies), `src/model_tests.rs`, `tests/fixtures/device_list.json`, `tests/fixtures/client_list_*.json`.
- **Build:** §5.4. Write the synthetic fixtures from §2.2's field lists: a main unit and a satellite (one with a base64 `custom_nickname`, one with only `nickname: "living_room"`), and about 10 clients across them: wired, 2.4, 5 and 6 GHz, a guest `interface`, one `online: false`, one with `ip: "UNKNOWN"`, one with an undecodable name, one with `<Error Decoding X>`, MACs with dashes in upper case.
- **Rules:** a unit's name is the decoded `custom_nickname`, else `preset_name(nickname)`, else its MAC. A missing `online` means `true`. An IP that doesn't parse as IPv4 or IPv6 becomes `None`. Missing `connection_type` → `Other("")`. A client or unit without a valid MAC is skipped. A `result` without the list → `Shape("no client_list")`.
- **Tests:** every rule above against the fixtures; `Mac::parse` accepts `AA-BB-CC-DD-EE-FF`, `aa:bb:cc:dd:ee:ff`, `aabbccddeeff` and rejects 11 or 13 digits and `gg`; `Connection::label`; `preset_name("living_room") == "Living room"` and `preset_name("") == ""`. If `tests/fixtures/real_client_list.json` exists (L1), it parses with no error and every MAC is valid; the test skips with a message when it doesn't.
- **Size:** about 350 lines.

### PS: The presence rules

- **Owns:** `plugins/deco/src/presence.rs` (bodies), `src/presence_tests.rs`.
- **Build:** §5.5, implementing D49–D51 exactly.
- **Tests:** a table-driven test. People Jim (adult, MAC A), Stacy (adult, MACs B and C), Halmi (adult, MAC D) and Kid (not adult, MAC E); consider_home 600 s, outage 600 s; t0 = 2026-11-11T08:00:00Z. Each row is an operation and the expected snapshot. It covers at least:
  1. Before any `observe`: `has_observed` is false.
  2. First poll at t0 sees A and B: Jim and Stacy `home`; Halmi and Kid `unknown`; `adult_home` `home` (on); online = number of online clients.
  3. Poll at t0+30 s sees only A: Stacy is still `home` (last seen t0, 30 s ago).
  4. Poll at t0+600 s without B or C: Stacy `not_home`, `away_since` t0. At t0+599 s she was still `home`.
  5. Poll sees C (Stacy's second MAC): Stacy `home` at once.
  6. Halmi never seen: `unknown` until a poll at ≥ t0+600 s, then `not_home` with `away_since` `None`.
  7. **Outage:** last good poll at t1 with Jim seen; no more `observe`; `snapshot(t1 + 20 min)`: Jim still `home` until `t1 + 600 s`, then `unavailable`, and never `not_home`. `online` is `None` from then on.
  8. After the outage, a poll without Jim at t2: if `t2 - last_seen ≥ 600 s`, `not_home` at once.
  9. `adult_home`: all adults `not_home` → off (Kid home doesn't matter); one adult `unknown` and none home → `unknown`; one `unavailable` → `unavailable`.
  10. **Restart:** `new` with a `Saved` where Jim was last seen 5 minutes ago; the first poll doesn't see him: `home` until 10 minutes after his last seen, then `not_home`.
  11. A client with `online: false` doesn't count as seen.
  12. The same MAC from two units: counted once, the first unit's name wins.
  13. `take_saved`: `changed` is true after the seen-set changes, and false on a second call with nothing new.
  14. Tracker attributes: `seen.unit`, `ip` and `connection` follow the last poll that saw the person.
- **Size:** about 450 lines, half of it the table.

### UI: The "who's home" page

- **Needs:** F0.
- **Owns:** `crates/lar-api/src/ui/presence.rs` (body), `templates/presence.html`, the link in `templates/status.html`, `tests/ui_presence.rs`.
- **Build:** `/ui/presence` reads states from `hub.states()` (every `device_tracker.*`, `binary_sensor.adult_home`, `sensor.deco_clients_online`) and calls `hub.call` for `deco.clients` (a service action, no target, empty data).
  - **People:** one row per tracker, sorted by name: the name, then "Home" with "on <deco> · <connection>", or "Away since 14:32" (local time in the system time zone, as the other UI pages use; "since yesterday 22:10" when it's not today; put the formatting in a function that takes a `TimeZone`, so tests pass one), or "Unknown"/"Unavailable". Each name links to the tracker's entity page (which has its history).
  - "Adult home: yes / no / unknown".
  - **Devices on the network (N):** one table per Deco unit (its name, model, IP), rows sorted as §5.10, with name, IP, MAC, connection, and the person if tracked. Offline clients are greyed with a CSS class. When the call fails (no Deco plugin, or it errors), show the error text in a notice and still show the people.
  - On the status page, one line under the plugins: "Who's home: Jim, Stacy" (or "nobody", or "unknown") linking to `/ui/presence`. Only when at least one `device_tracker.*` exists.
  - Every device-provided string is escaped (minijinja's auto-escape; no `|safe`). No JavaScript.
- **Tests** (`FakeHub`): states and a scripted `deco.clients` answer → the page lists people in order, the away time in `America/Los_Angeles`, units and clients in order, the person column; a client named `<script>` comes out escaped; a failed call shows the notice and the people; no trackers → "No one is tracked yet. Add people to plugins/deco.yaml."; the status page line appears only with trackers.
- **Size:** about 350 lines.

### CL: `lar presence`

- **Needs:** F0.
- **Owns:** the `presence` function and its helpers in `crates/lar/src/cli.rs`, `crates/lar/tests/presence_cli.rs`.
- **Build:** like `lar states`: `GET /api/states`, keep `device_tracker.*` and `binary_sensor.adult_home`. With `--clients`, also `POST /api/services/deco/clients?return_response`. Output (times in the system time zone, as `lar history` does; the formatting function takes a `TimeZone` so tests pass one):
  ```
  Jim     home      Living room · 5 GHz
  Stacy   away      since 14:32
  Halmi   unknown
  Adult home: yes
  ```
  `--clients` adds a table: `DECO  NAME  IP  MAC  CONNECTION  PERSON`, sorted as §5.10, offline ones marked `(offline)`. `--json` prints `{"people": […], "adult_home": …, "clients": …}` instead. No trackers → "No one is tracked. Add people to plugins/deco.yaml; `lar presence --clients` lists the devices." and exit 0. Hub not running → the same error and exit code as `lar states`.
- **Tests:** as `tests/states.rs`: `FakeHub` with trackers and a scripted `deco.clients`; the plain output (exact text), `--clients`, `--json` parses, no trackers, `deco.clients` failing (print the people and the error, exit 1), and the hub not running.
- **Size:** about 300 lines.

---

## 8. Wave 2 (2 chunks: SE, PL)

### SE: The Deco session

- **Needs:** CR and MK merged.
- **Owns:** `plugins/deco/src/session.rs` (bodies), `plugins/deco/tests/session.rs`.
- **Build:** §5.8 and §2.2.
  - **Login:** `keys` (once per `HttpDeco`; refetch only if a login fails with a protocol error) → `auth` (every login: new `seq` and signing key) → new `AesKeys` per login → `login`. Store `stok` and the `sysauth` cookie (read every `Set-Cookie` header; take `sysauth=<value>` up to `;`). Send it as a `Cookie` header; the shared `reqwest::Client` has no cookie store.
  - **Requests:** one at a time (a `tokio::sync::Mutex` over the session state, held across the request; this is a tokio mutex, so rule 4 holds). Each has `cfg.timeout`. The URL is built as a string; check that `reqwest` keeps the `;` in `;stok=` unencoded (a test reads the mock's request log).
  - **Answers:** HTTP 401 or 403, top-level or decrypted `error_code` -5002, or `data: ""` → the session is over: log in again (within D46's limits) and retry the request once. A second failure → `Unreachable`. Timeouts and connection errors → `Unreachable("timed out after 10s")` etc., with no retry (the next poll is the retry). Other non-zero `error_code` or undecryptable data → `Protocol`.
  - **Login answers:** `-5002` → `WrongPassword { attempts_left }`, and from then on every call returns that same error **without contacting the Deco** (D47). HTTP 403 on login → counts as a login that was refused; apply D46's backoff.
  - **D46:** remember the times of the last logins; if a new login would be the 4th within `window`, return `LoginBackoff(secs)` instead until `first_wait` has passed, doubling up to `max_wait`; a session that has lasted a whole `window` resets the count.
  - **Logout:** `admin/system?form=logout` with a 2 s timeout; errors ignored; forgets the session.
  - `Debug` of `HttpDeco` shows only the base URL and whether a session exists.
- **Tests** (`tests/session.rs`, against `MockDeco`, real time, `FixedRandom` from a seed; `LoginLimits` shortened to milliseconds):
  1. `units()` logs in once and returns the mock's units; a second call doesn't log in again (`logins() == 1`); `sign_errors()` empty.
  2. `clients(Some(unit))` and `clients(None)` return the right lists with decoded names.
  3. `kick()` then `clients` → one new login, the answer arrives, no error.
  4. Each `Fault`: `Http(500)` → `Unreachable`, no new login; `Http(403)`, `SessionExpired`, `EmptyData` → re-login and success; `Hang` → `Unreachable` after the timeout (set 300 ms); `Garbage` → `Protocol`.
  5. Wrong password: `WrongPassword { attempts_left: Some(4) }` (mock started with 5); further calls return it with `mock.logins()` unchanged.
  6. D46: kick before every request; the 4th login within the window gives `LoginBackoff`; after `first_wait` one more try; the wait doubles; a quiet window resets it.
  7. `logout()` sends `logout` and the next call logs in again.
  8. Secrets: run a login and a failure with a `tracing` subscriber capturing to a buffer at `trace` level; neither the password, the `stok`, the cookie nor the AES digits appear in the logs, the errors or `Debug`.
  9. `login_live` (`#[ignore]`): reads `LAR_DECO_HOST` and `LAR_DECO_SECRETS` (a path to a `secrets.yaml`; take `deco_password` from it), logs in, calls `units` and `clients` for each unit and for `default`, writes the **decrypted** `result` objects as pretty JSON into the directory `LAR_DECO_OUT` (never into the repo), logs out, and prints counts only.
- **Size:** about 550 lines.

### PL: The plugin

- **Needs:** PA and PS merged (CR and SE not needed: PL uses `FakeApi`).
- **Owns:** `plugins/deco/src/lib.rs` (the `Deco` bodies), `plugins/deco/src/plugin_tests.rs`.
- **Build:**
  - **`setup`:** parse and `validate`; declare one tracker per person (`EntityDesc` with the person's name), `binary_sensor.adult_home` ("Adult home") and `sensor.deco_clients_online` ("Devices online"); actions `deco.clients` and `deco.refresh` (service). Build `HttpDeco` from `ctx.http()`, `SystemRandom` and the config, unless `with_test_api` gave one. No network.
  - **`run`:**
    1. Load `Saved` from kv key `presence` (a parse error: log at warn and start empty).
    2. Loop: read units at start and every `units` interval (keep the last good list; with none yet, poll `default` only). Each poll asks every unit with `clients(Some(mac))`, in unit order; if all fail with `Unreachable`/`Protocol`, ask `clients(None)` once. A successful poll → `observe`; a failed one → nothing changes in `Presence`.
    3. After each poll, if `has_observed`, compute the snapshot and publish **only entities whose state or attributes changed** since the last publish (keep the last published values). Also re-evaluate on a timer every 10 s between polls, so `unavailable` arrives on time during an outage.
    4. `take_saved`: on `changed`, `kv_put_json("presence", …)`. On cancellation: save, `logout()`, return `Ok(())` within 1 s (the logout has its own 2 s cap, so cancel it after 1 s).
    5. Keep the latest units and clients (with `person` filled in) for `deco.clients`.
  - **Health:** `Ok` after a successful poll. A failed poll → `Degraded("the Deco is not answering")`; once polls have failed for `outage` → `Down("the Deco has not answered for N minutes: <last error>")`, with N fixed at the moment it goes `Down` (a reason that changed every minute would send a health event every minute). `WrongPassword` → `Down(<its message>)`, and the loop stops polling but keeps waiting for cancellation (D47). `LoginBackoff` → `Degraded(<its message>)`. Never put a password or `stok` in a reason.
  - **`call`:** `deco.clients` → §5.10's JSON from the cache, no request to the Deco. `deco.refresh` → wake the loop for an immediate poll and wait up to `refresh_wait` for it to finish; answer `{"clients": N}` or fail with the poll's error. Anything else → `UnknownAction`.
- **Tests** (`plugin_tests.rs`, `fake_ctx`, `FakeApi`, paused time, short `Timings`):
  1. `setup` declares exactly the expected entities and the two actions; bad config → `PluginError::Config` naming the field.
  2. First poll: trackers, `adult_home` and the count are published with §5.10's attributes; nothing was published before it.
  3. A second identical poll publishes nothing.
  4. Jim leaves: `not_home` exactly after `consider_home`, with `away_since`; returns: `home` at the next poll.
  5. Outage: `FakeApi::fail_all(Unreachable)` → health `Degraded`, trackers keep their state, then `unavailable` and `Down` after `outage`; `heal()` → everything back and `Ok`.
  6. Per-unit failure → `default` fallback is asked once and its answer is used.
  7. `WrongPassword` → `Down`, and `FakeApi::calls()` stops growing.
  8. kv: after a change, `presence` is saved; a new plugin with that kv and a first poll without Jim keeps him `home` until 10 minutes after his saved last-seen.
  9. `deco.clients` before and after the first poll; `person` set for tracked MACs; sort order.
  10. `deco.refresh` triggers a poll at once (check `calls()`), and returns the count.
  11. Cancellation: `logout` called, `run` returns within 1 s.
- **Size:** about 550 lines.

---

## 9. Wave 3 (E, and L1 with Jim)

### E: End to end, CI and footprint

- **Needs:** every agent card merged.
- **Owns:** `crates/lar/tests/deco_e2e.rs`, `dev/live-config/plugins/deco.yaml`, `dev/live-config/secrets.yaml.example`, `dev/ci-config/**`, `.github/workflows/ci.yml`, `budgets.toml`, the Phase 4 section of `bench/BASELINE.md`.
- **End-to-end test `deco_e2e.rs`** (real time, under 60 s), modelled on `dyson_e2e.rs`:
  1. Start `MockDeco` in-process with two units and clients including Jim's and Stacy's phones; write a temporary config from `dev/live-config` pointed at it, with `poll_interval_secs: 1`, `consider_home_secs: 3`, `outage_secs: 60`, `history: {flush_interval: 1s}`, and no other plugins.
  2. Start the real binary; wait for `READY`.
  3. Within 5 s: `lar presence` shows Jim and Stacy `home` and Halmi `unknown`; `lar presence --clients` lists the clients with their Deco; `GET /ui/presence` with the API token lists both.
  4. Remove Jim's phone from the mock: within 6 s he is `away`; `lar history device_tracker.jim` shows `home` then `not_home`.
  5. `mock.kick()`: the next poll logs in again, health stays `ok` in `lar status`, no state changes.
  6. SIGTERM: exit 0 within 5 s, and the mock saw `logout`. Start again with Jim still gone: he stays `not_home` and nothing is published before the first poll (check `lar history` shows no `unknown` row at the restart).
  7. A second run with a wrong password: `lar status` shows the plugin `down` with "rejected the owner password"; after 5 s the mock's `logins()` is still 1.
- **Live config:** `dev/live-config/plugins/deco.yaml` with `host: 192.168.68.1`, `password: !secret deco_password`, and an empty `people:` list with a commented example (Jim fills it in wave 4). `secrets.yaml.example` gains `deco_password`.
- **CI:** add a Deco to `dev/ci-config` the way the Dysons were added (`mock-deco` started by the workflow from a state file, with `--password-env`), so the footprint job measures with the plugin running. Check the workflow with `actionlint` if it's installed.
- **Footprint** (Mac, quiet machine, nothing else building): `cargo xtask size`, `cargo xtask startup --config dev/ci-config`, `cargo xtask idle --duration 10m --config dev/ci-config`. Add a "Phase 4" section to `BASELINE.md` with size, startup and idle against Phase 3, and the size of the new crates from `cargo bloat --profile bloat --crates` (`rsa`, `crypto_bigint`, `aes`, `cbc`, `md5`, `lar_plugin_deco`). If the size grows more than the 3 % ratchet, report the numbers and stop: the orchestrator decides with Jim whether to raise the baseline.
- **Size:** about 350 lines plus the measurements.

### L1: The first real login (the orchestrator with Jim)

- **Needs:** SE merged, and L0 step 2 (the password in `secrets.yaml`).
- **Steps:**
  1. Ask Jim to keep the Deco app open on his phone.
  2. Run SE's `login_live` with `LAR_DECO_HOST=192.168.68.1`, `LAR_DECO_SECRETS="…/Lar/secrets.yaml"` and `LAR_DECO_OUT` in the session's scratchpad. One run only: if the login is rejected, stop and ask Jim (D47).
  3. Record in §2.1: login worked or not; the units' `device_model`, `hardware_ver`, `software_ver`; the real `connection_type` and `interface` values; whether MACs come with dashes; whether `online` is present.
  4. Ask Jim whether the Deco app was signed out or showed an error. Record it in §2.1 and §14.
  5. Anonymise the answers (names → "Unit 1", "Client 1"…; MACs → `02:00:00:00:00:NN`; IPs keep the last octet only, on 192.0.2.0/24; no SSIDs or anything else identifying) and commit them as `plugins/deco/tests/fixtures/real_device_list.json` and `real_client_list.json`. Run PA's tests: the real-data test must pass. Delete the scratch copies.
  6. **If the login doesn't work** with the owner password: stop. Write down what the Deco answered, and draft a short plan for `presence_lan` (ARP and ping for the same entities, main plan §4.4) for Jim to decide on.

---

## 10. Launch order

Every agent card is in waves 0–3; wave 4 is the main session with Jim. With up to 4 agents at once (§3.3):

| Step | Start | When |
|---|---|---|
| 1 | F0 (and L0 with Jim) | now |
| 2 | CR, MK, PA, PS | F0 merged |
| 3 | UI, CL | as slots free up in step 2 |
| 4 | PL | PA and PS merged |
| 5 | SE | CR and MK merged |
| 6 | L1 (orchestrator) | SE merged and Jim's password in `secrets.yaml` |
| 7 | E | everything merged |

Each brief is §4 + §5 + the card, and starts with `git merge --ff-only main` and the card's own `CARGO_TARGET_DIR`.

---

## 11. Wave 4: Going live (main session with Jim)

Each step is small; stop and fix anything that surprises. Restart the service only between runs: not within 10 minutes of 00:00 (midnight tasks), 06:45 (Wakeup) or 19:30 (Bedtime).

1. **Upgrade the service.** `lar check --config "~/Library/Application Support/Lar"`; build `--release`; **`rm` `~/.local/bin/lar`, then copy** the new binary (never `cp` over it); `lar service install --config "…/Lar"`. Install builds `~/Applications/Lar.app` and retries "Bootstrap failed: 5" once; full steps in `docs/running-on-macos.md`.
2. **Local Network permission.** Check that the Dysons and the Deco connect. If they get "No route to host", follow the permission steps in `docs/running-on-macos.md` (open `Lar.app` once and click Allow).
3. **Pick the phones.** Copy `dev/live-config/plugins/deco.yaml` to the live config with no people. Restart. `lar presence --clients` lists the devices; Jim says which ones are his, Stacy's and Halmi's phones (and watches, if he wants them to count). Fill in `people:` (in the web UI's text editor for the Deco plugin, or the file), save, and the plugin restarts.
4. **First look.** `lar presence` and `/ui/presence` show the right people home right now, and the Deco units by name. `lar status` shows `deco` ok. Ask Jim whether the Deco app still works normally.
5. **Restart test.** Restart the service once: the trackers keep their states (no `unknown` row in `lar history device_tracker.jim`).
6. **The exit test.** For each of Jim, Stacy and Halmi, once: they leave the house with their phone; after about 10 minutes their tracker is `not_home`; when they come back it is `home` within a minute. Jim reports the real times; compare with `lar history device_tracker.<name>` and record them in §15. `binary_sensor.adult_home` goes `off` only if all three were out at once.
7. **Measure** with the real Deco, Dysons, Home Connect and LG connected: `cargo xtask idle --duration 10m --config "…/Lar"` (service stopped for the run), added to `BASELINE.md` against Phase 3's live number and main plan §3's ≤ 20 MB.
8. **Write back to the main plan** (revision 10):
   - §3: Phase 4's numbers.
   - §4.4: done; D44–D57 in short; Jim's Deco model and firmware; what L1 found about the Deco app's session.
   - §5.6: the four new crates, and that `rsa` 0.10 needs no `deny.toml` exception.
   - §5.5: `plugins/deco` and `tools/mock-deco`.
   - §6: Phase 4 done, without the week of watching.
   - §11: what Jim provided.
   - §10 (risks): the Deco firmware risk with what was learned.

**Rolling back** at any point: move `plugins/deco.yaml` out of the live config and restart. Nothing else depends on it yet.

---

## 12. Exit checklist

- [ ] Every agent card (F0, CR, MK, PA, PS, UI, CL, SE, PL, E) merged; `cargo test --workspace --all-features`, clippy and `cargo deny check` are clean on macOS, with no change to `deny.toml`.
- [ ] E's end-to-end test passes locally, and CI is green.
- [ ] L1: the real login works, and the anonymised real answers are committed and parse.
- [ ] The three trackers each matched one real leave and return (§11 step 6).
- [ ] `/ui/presence` and `lar presence` show who is home and the device list (§11 step 4).
- [ ] A restart keeps presence (§11 step 5).
- [ ] Footprint with the real Deco is in `BASELINE.md` and inside main plan §3's budgets.
- [ ] The main plan is updated (§11 step 8): revision 10.

---

## 13. What Jim needs to provide

**For L0:** the Deco model and firmware version; `deco_password` in `secrets.yaml`, typed by Jim; each adult's iPhone set to a Fixed private Wi-Fi address on the home network.

**For L1:** the Deco app open during the first login, and a word on whether it was signed out.

**For wave 4:** the Local Network permission for the new binary; which devices are whose; one real leave-and-return for each of Jim, Stacy and Halmi, with rough times.

---

## 14. Risks

| Risk | Mitigation |
|---|---|
| The owner password no longer logs in locally (some firmware moved to TP-Link ID only) | Jim's Deco speaks the current protocol (§2.1). L1 tries once; if it fails, stop and plan `presence_lan` instead |
| A wrong password locks the owner account | D47: one rejected login stops all logins; L1 runs once; E checks the mock sees exactly one attempt |
| Lar's login signs Jim out of the Deco app, or the app's login keeps ending Lar's session | One long-lived session (D46), re-login only when rejected, with a backoff; L1 and wave 4 step 4 check it on the real app |
| An iPhone sleeping off Wi-Fi looks like leaving | `consider_home` 10 minutes (D49); configurable; wave 4 step 6 checks real departures |
| Phones change MAC (rotating private addresses, new phone) | L0 step 3 sets Fixed addresses; a person can have several MACs (D54); the device list shows untracked devices to re-pick |
| The Deco or the network is down and everyone looks away | D49: away is only concluded from a successful poll; trackers become `unavailable`, never `not_home` |
| `device_list` disturbs the backhaul on some models | Read every 10 minutes only (D48) |
| The crypto is subtly wrong and the real Deco rejects it | CR's vectors from `openssl`; `mock-deco` written independently and checks every signature; L1 against the real Deco before wave 4 |
| The RSA crates add too much size | E measures with `cargo bloat`; the 3 % ratchet stops it for a decision |
| Household device names and MACs leak | Logged only at `debug`; never in health reasons; L1's fixtures anonymised before committing; the scratch copies deleted |
| Parallel agents fill the disk or the memory | At most 4 at once (HA VM off), one target directory each, deleted after merging, `df -h` before each batch |

---

## 15. Progress log

**2026-11-11:** drafted. The password-free probe in §2.1 was run from Claude's shell. No code yet.

**2026-11-11 (later):** F0, CR, MK, PA, PS, UI, CL, SE and PL merged (workspace: 1,014 tests, clippy and `cargo deny` clean; the workspace `rsa` gained the `pkcs1v15` feature). L0 done with Jim (§2.1). L1 done: the real login works; offline clients now have no unit and no `undefined` label. E running.

**2026-11-11 evening (wave 4):** live. The service runs the Phase 4 binary (upgraded 17:04 PST; "Bootstrap failed: 5" again, fixed by the plain `launchctl bootstrap`). **The Local Network permission carried over this time**: the Dysons reconnected and the Deco answered with no change in System Settings. People (by phone; watches ignored for now, Jim's call): Jim `jimPhone`, Stacy `stacyPhone`, Halmi `iPhone`. All three `home` at the first poll; the restart test (17:08) left one `home` row each, no `unknown`. Footprint on the CI workload in `bench/BASELINE.md` (Phase 4 section); size and idle RSS baselines raised.
- **Exit test, Jim (Wi-Fi off as a stand-in for leaving):** last seen 17:09:05; `not_home` at 17:19:22 (10 min 17 s: the grace period plus the next poll), `away_since` 17:09:05, `adult_home` stayed `on` (Stacy and Halmi home). Wi-Fi back about 17:29:55; `home` at 17:30:22, on Family room, 6 GHz.
- Still to do: Stacy and Halmi each leave and return once (§11 step 6); the live idle run with the real Deco (step 7); main plan revision 10 (step 8); push.

**2026-11-11 later evening:** at 17:35 the Dysons dropped with "No route to host", with the Local Network switch on. Turning it off and on and deleting it did not help, and macOS showed no prompt. A bare binary under launchd gets no prompt. Fix (commit 43eda93): the service now runs from `~/Applications/Lar.app` (bundle id `dev.lar.hub`). Opening the app once brought the prompt; after Allow, the service connected, and the grant survived a rebuild. See `docs/running-on-macos.md`.

**2026-11-13:** the live idle run (§11 step 7) was measured together with Phases 5 and 6: one 10-minute run on a copy of the live config with every real device, the Deco included (`bench/BASELINE.md`, "Live idle run with every real device"). Main plan revision 10 (§11 step 8) is written. Still owed: Stacy's and Halmi's leave-and-return.
