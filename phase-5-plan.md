# Lar Phase 5: implementation plan (Project Z: the Z-Wave sensors)

*Companion to [rust-home-hub-plan.md](rust-home-hub-plan.md) (revision 9, "the main plan"; Phase 4's write-back to revision 10 is still open) and the Phase 1–4 plans, whose code this builds on. Covers Project Z (main plan §7.1), moved forward from Phase 7 to Phase 5 at Jim's request. Drafted 2026-11-11. The work is cut into small, parallel chunks, each one a Sonnet subagent can finish on its own. Status: every agent card merged, L1 steps 1–3 done (2026-11-12); L0 steps 2–3, the rest of L1 (pairing) and wave 6 remain. See §17.*

---

## 1. What Phase 5 delivers

Jim, 2026-11-11: *"Please plan Project Z. I'd like to work on the sensors next."* Then: *"I am fine reconnecting all Z-Wave objects to the new setup in Lar."*

In one line: Lar gets its own Z-Wave driver in Rust. It takes over the USB stick on the Mac mini, pairs Jim's 7 Ring sensors again (5 door contacts, 2 flood-and-freeze) with new S2 keys of its own, and turns their reports into entities, history and leak alerts. No Z-Wave JS runs, and the HA VM stays off.

**Why now:** the sensors have reported to nothing since 2026-11-07, when the Z-Wave JS add-on stopped (main plan §2). With the HA VM off, a water leak today alerts nobody.

**What re-pairing changes:** Lar doesn't need the old network keys from HA, so nobody has to boot the HA VM. Instead, Lar must remove each sensor from the old pairing and pair it again with S2 security, which needs the 5-digit PIN printed on each sensor. That pulls classic pairing (part of the main plan's milestone Z3) into this phase.

### 1.1 What "done" means

- `zwave-cli info` lists the stick and its nodes (main plan milestone Z0).
- An NVM backup of the stick exists from before the first change, and another from after the last sensor is paired (D69).
- All 7 sensors were removed from the old pairing and paired again by Lar with S2 (Z3's exit, seven times over).
- Each door was opened and closed once, and each leak sensor was wet and dried once. Lar's entity followed within about a second each time (Z1's exit; there are no Z-Wave JS logs to compare with any more).
- After a service restart, the first door that opens still reaches Lar (D64).
- A wet leak sensor sends an ntfy push at priority 5. A sensor that stays quiet past its limit sends a push at priority 4 (D73).
- Lar's footprint with the real stick is measured. It is inside main plan §3 (≤ 3 MB extra idle memory for the driver) and the per-PR ratchet, or the baseline is raised as a visible decision.
- **No week-long watching** (Jim's rule since Phase 3). The phase closes once the one-time checks in §14 pass.

### 1.2 Decisions this plan makes

Numbering continues from the Phase 4 plan's D44–D57. Wave 6 writes them back into the main plan.

| # | Decision | Why |
|---|---|---|
| D58 | **Roadmap.** Project Z moves from Phase 7 to Phase 5. Comfort + HomeKit becomes Phase 6 and the public alpha Phase 7. Security (8), Project A (9) and announcements (10) keep their numbers. **Scope:** milestone Z0 (talk to the stick), Z1 (S2 reports), from Z2 only the lifeline and wake-up setup a new pairing needs, and from Z3 classic pairing and removal with S2 and the NVM backup. Still later, with Z4: re-interviews, Configuration parameters, SmartStart, NVM restore, removing dead nodes, Long Range, S0 and firmware updates. | Jim wants the sensors next, and is fine pairing them again (2026-11-11). Nothing else in Z2–Z4 is needed for 7 sensors to report. |
| D59 | **Crates.** `crates/lar-zwave`: the driver, a library with no `lar-*` dependency (main plan §7). `tools/zwave-cli`: a standalone binary for info, backup, keys, watch, pairing and removal. `plugins/zwave`: the thin Lar adapter. `tools/mock-zwave`: a fake stick (library, plus a binary on a pseudo-terminal) for tests and CI. | Same split as the main plan: the driver is useful without Lar, and the plugin stays small. |
| D60 | **Serial port through `rustix` termios and tokio's `AsyncFd`.** Raw mode, 115,200 baud, 8N1, no flow control; opened with `O_NONBLOCK`, `O_NOCTTY` and `O_CLOEXEC`; exclusive (`TIOCEXCL` if `rustix` offers it, otherwise `flock`), so a second program gets "busy" instead of stealing bytes. Unix only (macOS and Linux); Windows waits with the rest of Windows support. | `serialport` (and `tokio-serial`, which wraps it) is MPL-2.0, which `deny.toml` rejects (§2.3). Its API also blocks. The termios setup is about 100 lines. |
| D61 | **Crypto crates:** `ccm` 0.6 and `cmac` 0.8 (RustCrypto, MIT/Apache-2.0). They must share `aes` 0.9 and `cipher` 0.5 with the Deco plugin. CTR_DRBG is written by hand over `aes` (about 60 lines, checked against NIST vectors). **X25519 comes from `ring`** (`agreement::X25519`, ephemeral keys), not `x25519-dalek`. Random bytes go through a `Random` trait as in Phase 4's D56. | `ring` is already in the binary, and rustls already links its X25519, so the key exchange costs no size. A controller's key pair is used for one pairing only, so ephemeral keys are enough. `ring` can't be given a fixed seed, so key-exchange tests are round trips (§3.2). |
| D62 | **The stick is protected.** The driver can only send the Serial API functions in §5.4's `ALLOWED` list. There is no encoder at all for the others: `SetDefault` (0x42, erases the network), RemoveFailedNode, ReplaceFailedNode, learn mode, NVM write and firmware update. Pairing (`AddNodeToNetwork`, 0x4A) and removal (`RemoveNodeFromNetwork`, 0x4B) are only reachable from `zwave-cli include` and `exclude`, never from the plugin. **Sensors move one at a time: remove, then pair again.** The stick is never erased. | There is no spare stick (main plan §11). A bug must not be able to wipe the network. Moving one sensor at a time means the first one is a pilot, and a failure leaves the others untouched. |
| D63 | **Security: S2 only.** When a sensor asks for S2 Authenticated, Lar grants it **if Jim gave the sensor's PIN**; with `--no-pin`, Lar grants only S2 Unauthenticated. Access Control only if the sensor asks for it and a PIN was given. No S0, Long Range, multicast, Transport Service, Multi Channel or CRC-16 unless L1 meets them (each would be a small extra card). The class of each node is in the plugin's config (`security:`, printed by `zwave-cli include`). If it isn't, the driver learns it by trying each key the first time it sets up a SPAN with the node. | Authenticated pairing needs the PIN to stop a man-in-the-middle during pairing. Unauthenticated is still encrypted; it's the fallback if a sensor's PIN can't be found. The key trial lets `zwave-cli watch` work without a config. |
| D64 | **S2 sessions live in memory only.** Lar answers a Nonce Get with a Nonce Report (SOS flag set, new receiver entropy). It answers a frame it can't decrypt (no SPAN after a restart, or out of step) the same way; the sensor then sends the frame again with a new SPAN. If a node answers one of Lar's frames with a Nonce Report (SOS), Lar sends that frame again once, with a new SPAN. When Lar must send and has no SPAN, it sends a Nonce Get and holds the frame until the Nonce Report arrives. A duplicate (the same sequence number as the node's last frame) is dropped **before** a nonce is used, so the SPAN stays in step. A plain (unencrypted) report from a node with a known S2 class is dropped and counted, never published. | This is how S2 recovers by design, so nothing has to be saved. The wave 6 restart test proves it on the real sensors. Dropping plain reports means nobody can fake a door state without the key. |
| D65 | **What Lar sends.** In normal running, only replies: a Supervision Report (SUCCESS, same session id, same security class) to every Supervision Get; Wake Up No More Information after each Wake Up Notification, so the sensor sleeps again at once; and S2 nonce frames (D64). Right after pairing a node, a short setup: the lifeline (Multi Channel Association if the node lists it, otherwise Association: group 1 → the controller), Wake Up Interval Get, then Set with the same interval and the controller as destination, Battery Get, and then No More Information. Transmit options: ACK, AUTO_ROUTE and EXPLORE (0x25). A reply that fails is counted and logged at `debug`; it never stops the driver. | The lifeline and the wake-up destination are how a sensor knows where to report. Z-Wave JS set them at the old pairing; a new pairing must set them again. Nothing else is needed for sensors. |
| D66 | **Link layer** as in the Serial API specification (§4 rule 1): one command in flight at a time; the stick must ACK within 1,600 ms; up to 3 retransmissions after a NAK, a CAN or no ACK, waiting 100 ms + n × 1,000 ms; a response within 10 s; a SendData callback within 65 s; a frame that stops arriving half-way is dropped after 1,500 ms. A NAK at open clears anything the stick half-received. Every good frame from the stick is ACKed at once; a bad checksum gets a NAK. **Card LK confirms each number against the specification.** | These are the specification's numbers, and the ones Z-Wave JS uses. |
| D67 | **Nodes and entities come from the config** (§5.12). Each node has an `id`, a `name`, a `kind` (`contact` or `leak`) and usually its `security`. Entities: for a contact, `binary_sensor.<slug>` (door, `on` = open), `binary_sensor.<slug>_tamper` and `sensor.<slug>_battery`; for a leak sensor, `binary_sensor.<slug>_leak`, `binary_sensor.<slug>_freeze`, `binary_sensor.<slug>_tamper` and `sensor.<slug>_battery`. Attributes: `device_class` and `node_id`; the battery also has `unit_of_measurement: "%"` and `state_class: measurement`. Nodes in the stick but not in the config get no entities; `zwave.nodes` lists them and the log names them once. | Readable, stable entity ids. Neither the stick nor the sensors know any names. |
| D68 | **How reports map to entities** (§6, card CC confirms every code against the Z-Wave Alliance's notification list): Access Control (type 0x06) event 0x16 → door `on`, 0x17 → `off`; **and, as the real Ring Contact Sensor (2nd Gen) sends (L1, 2026-11-12), Home Security (0x07) event 0x02 (or 0x01) → door `on`, idle with parameter 0x02 (or 0x01) → `off`, for `contact` nodes only.** Home Security (0x07) event 0x03 (cover removed) → tamper `on`; idle (event 0x00 with parameter 0x03) → `off`. Water Alarm (0x05) events 0x01/0x02 → leak `on`; idle → `off`. Heat Alarm (0x04) under-heat events (0x05/0x06) → freeze `on`; idle → `off`. Battery 0–100 → that number; 0xFF ("low") → `0` with `low_battery: true`. Binary Sensor Report and Basic Set/Report act on the kind's main entity as a fallback. Device Reset Locally → health `Degraded` naming the node. Anything else only counts as "heard". | These are the events Ring's sensors are expected to send; L1 checks them on the real sensors before go-live. |
| D69 | **NVM backups, from the CLI only.** `zwave-cli backup FILE`: radio off, read the stick's NVM in chunks (NVM Backup/Restore: open, read, close), radio back on, also after any error. The driver also turns the radio on at every start. The file is mode 0600 and lives outside the repo. L1 takes one **before the first change** (the old network) and one **after the last pairing**. It is the same raw image Z-Wave JS's controller backup reads (card BK checks), so Z-Wave JS UI could restore it in an emergency. Restore in Lar is later. | Cheap insurance, and the only way back if the stick ever loses its memory. |
| D70 | **Lar makes its own keys.** `zwave-cli keys --secrets FILE` generates three random 128-bit S2 keys (Access Control, Authenticated, Unauthenticated) and appends them to Lar's `secrets.yaml` as `zwave_s2_access_control`, `zwave_s2_authenticated` and `zwave_s2_unauthenticated`. It keeps mode 0600, refuses if any `zwave_` key already exists, and never prints a key. `plugins/zwave.yaml` refers to them with `!secret`. `NetworkKey` and every derived key have a redacting `Debug`. **`secrets.yaml` must be backed up with the NVM backup:** without the keys, every sensor has to be paired again. | Nobody types or sees the keys. The old HA keys stop mattering. |
| D71 | **Availability.** A node's entities become `unavailable` when nothing at all (not even a frame Lar couldn't decrypt) was heard from it for `quiet_after_hours` (default 25, can be set per node). When the stick has been unreachable for `outage_secs` (default 120), every entity becomes `unavailable`. When a node speaks again, its entities go back to their last known values until a new report changes them. Last-heard times are saved with `kv_put_json`, so a restart doesn't reset the clock. States restored from `lar.db` stay until the node next speaks (Phase 4 D50). `run` reopens the stick itself, waiting 1 s doubling to 60 s, instead of returning an error, so it keeps running to apply the outage rule (as Phase 4 D47 did). Health is `Down` while the stick is gone, so the existing monitor alerts after 10 minutes. | "Unknown" must never look like an answer (Phase 1 D4, Phase 2 D18). Keeping the last value after a missed check-in matches what HA showed. |
| D72 | **No new web UI page.** The entities appear on the existing entity pages, with history. The action `zwave.nodes` returns the node table (id, name, kind, class, last heard, frames, decrypt failures, plain frames dropped, failed replies); `lar call zwave.nodes` prints it. Health text: "stick OK: Z-Wave 7.x, home ABCD1234, 7 nodes". | Small phase; the data is already visible. |
| D73 | **Alerts are YAML automations, with no new code.** `automations/leak_alert.yaml`: any `*_leak` or `*_freeze` entity turns `on` → `notify.ntfy` at priority 5, then a 15-minute delay with `mode: single` as the cooldown (HA's had 15 minutes). `automations/zwave_quiet_alert.yaml`: any Z-Wave entity `unavailable` for 30 minutes → priority 4. Doors opening send nothing: that is the alarm, Phase 8. | The engine already has state triggers with `to` and `for` and entity lists. Pushover's critical alerts come with Phase 6's LG/Pushover go-live. |
| D74 | **One program owns the stick.** While the service runs the `zwave` plugin, `zwave-cli` says "busy (is the Lar service running with the zwave plugin?)". All pairing in L1 happens **before** `plugins/zwave.yaml` is installed, so the service keeps running the other plugins meanwhile. After go-live, pairing a new or replaced sensor means moving `plugins/zwave.yaml` out and restarting, until a later phase adds pairing to the plugin. | Pairing from the CLI is far simpler than an interactive flow in the plugin. |
| D75 | **The PIN.** `zwave-cli include` asks for the sensor's 5-digit PIN (the first block of its DSK) **before** it starts pairing, so Jim can type it at the Mac and then walk to the sensor. After the key exchange it prints the rest of the DSK the sensor sent, for comparing with the label. Jim types the PIN himself in the Terminal; it is never logged or passed as an argument. A test-only `ZWAVE_PIN` environment variable feeds it in tests. | Pairing mode can wait several minutes for the button press (`--wait`, default 5 minutes), so the order "PIN first, then the button" avoids a race. |
| D125 | **A silent radio gets a soft reset (added 2026-11-22).** If no sensor at all is heard for `radio_silent_after_minutes` (default 120) while the stick is open, the plugin sends Serial API Soft Reset (0x08, now in `ALLOWED`), closes the stick, waits 5 s and opens it again. Every entity is `unavailable` and the plugin's health is down, with advice to unplug the stick, until any node speaks. One reset per silence. | On 2026-11-21 at 15:31 PST the stick's radio stopped passing on frames while its Serial API kept answering. Lar saw no error, and each sensor only went quiet 25 hours later. A service restart did not help; unplugging the stick did. Soft Reset restarts the same chip without a hand on the stick and keeps the network in NVM. The monitor turns a down health into an alert after 10 minutes and sends "recovered" when it heals. |
| D76 | **History needs no new code.** Binary sensors are text rows written on change; the battery is numeric with statistics (Phase 3 D31). | The recorder already handles any entity. |

### 1.3 Out of scope

SmartStart (QR codes), NVM restore, removing dead nodes (`RemoveFailedNode`), re-interviews and Configuration parameters, S0, Long Range, multicast, Transport Service, Multi Channel, firmware updates, route rebuilds, pairing from the plugin or the web UI, a Z-Wave page in the web UI, the alarm panel and door alerts (Phase 8), Pushover critical alerts (Phase 6), Windows serial ports, importing anything from Z-Wave JS, and the Ring doorbell.

---

## 2. Findings (2026-11-11)

### 2.1 The stick, seen from the Mac

From Claude's shell, read-only:

- The port is `/dev/cu.usbserial-5A490391011` (and its `tty.` twin). The name includes the USB serial number, so it stays the same after replugging.
- USB id `1a86:55d4` ("USB Single Serial"): a WCH CH9102 USB-to-serial chip, driven by macOS's built-in DriverKit driver (`AppleUSBCHCOM`). No vendor driver is needed.
- Mode `crw-rw-rw-`: any user can open it, including the launchd service.
- `lsof` shows nothing holding it open (Z-Wave JS stopped on 2026-11-07; the HA VM has been off since 2026-11-09/10).
- Which Z-Wave chip and firmware sit behind the serial chip is unknown until the first `zwave-cli info` (L1). The main plan says 700 or 800 series. 700-series firmware older than SDK 7.17.2 has a known lock-up bug; L1 records the version.

**First contact (L1 steps 1–3, done 2026-11-12 ahead of the pairing session):**

- `zwave-cli info`: library **Z-Wave 7.23**, chip type 8 version 0 (800 series), manufacturer 0x0000, product type 0x0004, id 0x0004, home id **CB1544AD**, the stick is node **1**, RF region **USA (Long Range), 0x09**. Nodes 2, 3, 4, 5, 6, 7 and 9: seven sleeping notification sensors (generic 0x07, specific 0x01), the old pairings of the 7 Ring sensors. 7.23 is past the 7.17.2 lock-up bug: no firmware update needed.
- The stick was in **16-bit node id mode** (left by Z-Wave JS), and the first `info` misread it. Two fixes, commit d4423be: the Serial API Setup list's extended bitmask starts at byte 2, not 1; Memory Get Id now runs after the switch to 8-bit ids. The driver sets 8-bit ids at every start (D62).
- **NVM backup before any change:** `~/Library/Application Support/Lar/zwave-nvm-CB1544AD-before.bin`, 40,960 bytes, mode 0600, SHA-256 `a589df56e955e4547bd9cd2bd0973a63f1dc6d60e84c9e34eda0694cfd25943a`. The home id appears inside it. Read with function 0x3D. The stick answered normally right after, with no soft reset.
- **Keys:** `zwave-cli keys` added `zwave_s2_access_control`, `zwave_s2_authenticated` and `zwave_s2_unauthenticated` to the live `secrets.yaml` (still 0600). `zwave-cli watch --secrets …` reads them and runs on the stick. **Jim: back up `secrets.yaml` together with the NVM backup.**

### 2.2 The sensors

From main plan §4.6: 5 Ring Alarm Contact Sensors (gen 2) and 2 Ring Alarm Flood & Freeze Sensors, all Z-Wave. **Expected, to be confirmed in L1:** they ask for S2 Authenticated, report through Notification v8 wrapped in Supervision, send battery reports, and wake up every few hours. Their node ids in the old network are unknown until L1's `info`; pairing gives them new ids anyway.

**Ring's steps (L0 step 1, 2026-11-11),** from Z-Wave JS's device database (`packages/config/config/devices/0x0346/contact_sensor_gen2.json` and `flood_freeze_sensor.json`, manufacturer 0x0346), which quotes Ring's Z-Wave manuals. Ring's own support PDFs now redirect to the support home page.

- **Contact Sensor (2nd Gen)** (model 4SD2SZ-0EN0, product type 0x0201, ids 0x0301/0x0401/0x0601). *Pairing (Classic):* press and hold the front button for about 3 seconds, then release. The green LED blinks three times and pauses, over and over. On a time-out it blinks red and green. Solid green means S2 Authenticated pairing worked; solid red means it failed. *Removal:* with the controller in removal mode, tap the pinhole button with a paper clip. The pinhole is in the battery compartment, under the back bracket. The red LED goes solid when the sensor has left. *Factory reset* (only if removal fails): hold the pinhole button for 10 seconds, until the fast green blinking stops. *PIN:* on the back of the sensor, under the QR code, and on the box. *Lifeline:* group 1, up to 5 nodes. Config parameters exist (heartbeat interval, retries, LED, Supervision report time-out); this phase sets none of them.
- **Flood & Freeze Sensor** (model 4SF1S8-0EN0, product type 0x0501, id 0x0101). The database only quotes Ring's app flow. *Pairing:* the sensor starts pairing when it powers up (pull the clear battery tab, or take the battery out and put it back); Classic pairing by pressing the Setup button is expected but **not yet confirmed — check in L1**. *Removal:* with the controller in removal mode, take the battery out and put it back. *Factory reset:* hold the Setup button for 10 seconds, until the LED ring stops blinking. *PIN:* on the back of the sensor (under the twist-off lid) and on the box. No association groups are listed; L1 checks that the lifeline Set works.

### 2.3 Crates (checked with `cargo info`, 2026-11-11)

- `serialport` 4.10.1 is **MPL-2.0**, which isn't in `deny.toml`'s allow list (D60).
- `rustix` 1.1.6 is already in `Cargo.lock` as a dev dependency (through `tempfile`). Its license (`Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT`) is allowed.
- `ccm` 0.6.1 and `cmac` 0.8.0: MIT/Apache-2.0, Rust 1.85+. `ctr` 0.10.1 isn't needed (D61).
- `ring` 0.17.14 (already a direct dependency) has `agreement::X25519` with ephemeral keys.

### 2.4 No HA needed

No HA backup is on this Mac (searched `~/Downloads` and Spotlight). Since Jim re-pairs everything, the old keys in HA's Z-Wave JS add-on config don't matter, and the HA VM stays off. They stay a fallback for sensors not yet moved (§16).

### 2.5 Phase 1–4 facts that shape this plan

- A plugin is an `Integration` (`crates/lar-plugin-api/src/integration.rs`). `plugins/deco/src/lib.rs` is the closest example: a trait seam to the device, a fake for tests (`Deco::with_test_api`), and `run` that handles its own reconnects.
- `Ctx` gives `publish`, `add_entities`, `kv_get_json`/`kv_put_json`, `set_health`, `now()` and `cancelled()`. Attributes are a `serde_json::Map`.
- The monitor alerts when a plugin stays `Down` for `plugin_down_after` (10 min). It doesn't watch entities, hence D73's automation.
- State triggers support `to`, `from`, `for` and lists of entities (`crates/lar-automation/src/trigger/state.rs`).
- macOS Local Network privacy doesn't apply to serial ports.
- Phase 4's leftovers (Stacy's and Halmi's leave-and-return, the live idle run, main plan revision 10) don't touch this work and can finish in parallel.

---

## 3. How the work is split

### 3.1 Waves

```
Wave 0   F0  contracts + skeletons: lar-zwave, zwave-cli, plugins/zwave, mock-zwave, new crates   (one agent)
         L0  with Jim: Ring's pairing and removal steps, each sensor's PIN
         │
Wave 1   batch A: FR frames + Serial API · CK crypto · CC command classes · PT serial port
(6)      batch B: MK mock stick · PL the plugin (against FakeStick)
         │
Wave 2   LK link layer (needs FR) · S2 S2 sessions (needs CK, CC) · BS S2 pairing state machine (needs CK)
(3)      │
Wave 3   DR the driver (needs LK, S2, CC; tests with MK) · BK NVM backup (needs LK, MK)
(2)      │
Wave 4   IN pairing and removal, with their CLI commands (needs DR, BS) · CL zwave-cli info/backup/keys/watch (needs DR, BK)
(2)      │
Wave 5   E   end to end, CI, footprint (needs every card)
         L1  with Jim: first contact, backups, keys, then pair the 7 sensors one by one (needs IN, CL)
         │
Wave 6   going live with Jim: config, automations, service upgrade, drills, write-back
```

Critical path: F0 → CK → S2 → DR → IN → L1 → wave 6. LK runs beside S2, BS beside DR, and E beside L1.

### 3.2 Why this split works

As in Phases 1–4: contracts are frozen first, every file has exactly one owner, every boundary has a fake, and every judgment call is decided in the card.

- **Pure parts are split from the I/O.** FR (bytes ↔ frames), CK (crypto), CC (command bytes ↔ reports) and BS (the pairing state machine) touch no socket and no clock, so they get exact expected values.
- **Two seams.** The link runs over any `AsyncRead + AsyncWrite`, so tests use `tokio::io::duplex` or `mock-zwave`; only PT touches a real file descriptor. The plugin talks to the driver through the `Stick` trait, so PL tests against `FakeStick` from wave 1.
- **`mock-zwave` is written independently of the driver.** It has its own frame encoder and doesn't use `lar-zwave`. It never encrypts: tests that need S2 traffic plug in `SimNode` (written by DR and IN on top of `lar-zwave`), which plays the sensor. So S2 is checked against itself there. The independent checks are: CK's published vectors (RFC 4493, RFC 3610, NIST CTR_DRBG), any outside S2 vectors CK or S2 can find (§4 rule 1), and, in the end, L1's pilot sensor.
- **The fakes:** `FakeStick` (PL), `MockStick` (LK's integration test, DR, BK, IN, CL, E), `SimNode` (DR, IN, E), `FakeBackend` (PL), `FixedRandom` (CK, S2, BS, DR).

### 3.3 Orchestrator checklist

Same as Phase 4 §3.3, with these changes:
- Each chunk is an `Agent` call with `model: sonnet` and `isolation: worktree`. Its prompt is **§4 + §5 + its card**. Agents may read the main plan, this plan's §1–§2, and the Phase 1–4 plans for background.
- Each brief starts with `git merge --ff-only main` and the card's own `CARGO_TARGET_DIR`.
- **At most 4 agents at once** (the HA VM stays off). Run `df -h ~` before each batch, keep 15 GB free, and delete a card's target directory after merging it.
- Review every diff against its card before merging. Send fixes back to the **same** agent with `SendMessage`.
- After each merge batch, run §4 rule 8 for the whole workspace, plus `cargo deny check`.
- **No agent opens the real stick.** Only the orchestrator does, in L1 and wave 6. Every real-stick test is `#[ignore]`, named `*_live`, and reads the port from `ZWAVE_PORT`.
- **Nothing restarts the live service before wave 6.** No card touches the other plugins, the automation engine or `lar-history`.

### 3.4 Cargo.lock

F0 adds the new workspace crates and `ccm`, `cmac` and `rustix` (D61). No other chunk adds a crate. If a merge conflicts on `Cargo.lock`, take `main`'s and run `cargo check --workspace`.

---

## 4. Rules for every chunk (paste into every brief)

1. **Read first:** main plan §1, §3, §5 and §7.1; this plan's §1, §2, §5 and your card. Before using a crate, read its docs.rs page for the pinned version (`ccm` 0.6, `cmac` 0.8, `aes` 0.9, `rustix` 1, `ring` 0.17, `tokio` 1.54, `clap` 4.6, `schemars` 1, `serde-saphyr` 2, `jiff` 0.2 may be newer than you remember). **Protocol references**, read for facts only, no code copied:
   - Silicon Labs, *Z-Wave Host API Specification* (the Serial API; the older document is INS12350, *Serial API Host Application Programming Guide*).
   - Z-Wave Alliance, *Z-Wave Long Range and Z-Wave Application, Management and Transport Command Class Specification* (Security 2, Supervision, Notification, Battery, Wake Up, Association), and the Alliance's list of notification types and events.
   - Z-Wave JS (MIT), mainly `packages/serial`, `packages/core/src/security` and `packages/cc/src/cc/Security2CC.ts`, as the reference implementation.
   - The open-source Z-Wave protocol stack's `libs2` (Z-Wave Alliance). Check its license before reusing a test vector, and cite the file.

   Cite the section or file for every protocol fact you rely on, in a comment and in your report.
2. **Stay in your files.** Edit only the files your card says you own. If you need a change anywhere else, especially to a §5 contract, don't make it. Finish what you can, and put a "contract change request" with the exact diff in your report.
3. **No new dependencies** beyond `[workspace.dependencies]`.
4. **Lar runs on tokio's single-threaded (`current_thread`) runtime. Never block it:**
   - serial I/O only through `AsyncFd`; no blocking reads or writes
   - no other file or database I/O on it (opening the tty is one quick non-blocking syscall and is allowed)
   - no `std::thread::sleep`, no CPU-heavy work
   - never hold a `std::sync` lock across `.await`

   Every long-running loop also waits on cancellation and exits within 1 s of it.
5. **Errors:** no `unwrap()`/`expect()` outside tests, unless a comment says why it can't fail. No `unsafe` (the workspace forbids it). `thiserror` types for public errors; `anyhow` only in binaries, the mock and tests. **Never panic on bytes from the stick or a node:** every parser returns an error for short or odd input.
6. **Secrets never leak.** Network keys, derived keys, the temporary pairing key, entropy inputs, CTR_DRBG state, nonces and the PIN never appear in logs, errors, health reasons, `Debug` output or test snapshots. Wrap them in types with a redacting `Debug`, and write a test that proves it. Decrypted payloads appear only at `trace`.
7. **Tests are deterministic.**
   - No real stick. A test that needs one is `#[ignore]`, named `*_live`, and reads `ZWAVE_PORT` (and `ZWAVE_SECRETS` for a secrets file path) from the environment.
   - Timing logic over `tokio::io::duplex` or `FakeBackend` uses `#[tokio::test(start_paused = true)]`. Pseudo-terminal tests use real time, under 3 s of real waiting each.
   - Random bytes come from `FixedRandom`. X25519 key pairs come from `ring` and can't be fixed, so tests of the key exchange are round trips.
   - Never depend on the machine's time zone.
8. **Done** means all three pass in your worktree, and then you commit to your branch (replace `<card>` with your card's name in lowercase):
   ```
   CARGO_TARGET_DIR=/Users/jimhe/.cache/lar-target-<card> CARGO_BUILD_JOBS=4 PATH=/Users/jimhe/.cargo/bin:/usr/bin:/bin cargo fmt --all --check
   CARGO_TARGET_DIR=/Users/jimhe/.cache/lar-target-<card> CARGO_BUILD_JOBS=4 PATH=/Users/jimhe/.cargo/bin:/usr/bin:/bin cargo clippy -p <your crate> --all-targets --all-features -- -D warnings
   CARGO_TARGET_DIR=/Users/jimhe/.cache/lar-target-<card> CARGO_BUILD_JOBS=4 PATH=/Users/jimhe/.cargo/bin:/usr/bin:/bin cargo test -p <your crate> --all-features
   ```
   Your shell rejects `source`, heredocs and `$HOME`; write files with the Write tool. Don't build `--release` unless your card says so.
9. **Docs:** a one-line doc comment on every public item. Comments explain *why*, not what.
10. **Report back** in at most 40 lines: what you built and the files you touched; the number of tests and their result, and the exact commands you ran; anything that differs from your card, and why; contract change requests and open questions; the protocol facts you looked up, with their sources.

---

## 5. Contracts (written by F0, frozen once it merges)

Signatures are binding. F0 makes them compile, using `todo!()` where another card owns the body. Pseudocode in `/* … */` shows intent, not exact fields. Every public data type derives `Clone, Debug, PartialEq`, plus `Eq` where it can, except the secret-holding ones, which have a hand-written redacting `Debug`. `lar-zwave` has no `serde` dependency.

### 5.1 Workspace changes

| Change | Notes |
|---|---|
| New crates | `crates/lar-zwave` (`lar-zwave`, library), `tools/zwave-cli` (binary `zwave-cli`), `plugins/zwave` (`lar-plugin-zwave`), `tools/mock-zwave` (`mock-zwave`, library + binary). Add them to `members` and to `[workspace.dependencies]` as path dependencies. |
| External crates | `ccm = "0.6"`, `cmac = "0.8"`, `rustix = { version = "1", default-features = false, features = ["std", "termios", "fs", "pty"] }` (drop `pty` from the default set and enable it only in `mock-zwave` and dev-dependencies if `cargo bloat` shows a cost). Check with `cargo tree -d` that `aes`, `cipher` and `digest` each appear once; report any duplicate. |
| `lar-zwave` dependencies | `aes`, `ccm`, `cmac`, `ring`, `rustix`, `tokio` (with `net` for `AsyncFd`), `thiserror`, `tracing`. Dev: `mock-zwave`, `tokio` (`test-util`, `rt-multi-thread`). |
| `mock-zwave` dependencies | `tokio`, `rustix` (`pty`), `serde_json`, `anyhow`, `tracing`. **No dependency on `lar-zwave`.** |
| `zwave-cli` dependencies | `lar-zwave`, `clap`, `tokio`, `ring` (SHA-256 of backups), `jiff`, `anyhow`. Dev: `mock-zwave`. |
| `lar-plugin-zwave` dependencies | `lar-plugin-api`, `lar-zwave`, `async-trait`, `anyhow`, `jiff`, `schemars`, `serde`, `serde_json`, `thiserror`, `tokio`, `tracing`. Dev: `lar-plugin-api` (`testing`), `tokio` (`test-util`). |
| `lar` | Feature `zwave = ["dep:lar-plugin-zwave"]`, added to `default`; `lar-plugin-zwave` optional; `mock-zwave` and `lar-zwave` as dev-dependencies (E's test uses `SimNode`). `plugins.rs` gains the `zwave` entries. |
| `deny.toml` | No change expected. If `cargo deny check` fails, F0 reports it and stops; it doesn't add exceptions. |

### 5.2 File ownership

```
Cargo.toml                                                                         [F0]
crates/lar-zwave/Cargo.toml  src/lib.rs (in full)  src/security/mod.rs (in full)   [F0]
crates/lar-zwave/src/serial/mod.rs (in full)                                       [F0]
crates/lar-zwave/src/serial/frame.rs  src/api.rs (signatures)                      [F0]
                 (bodies)  tests/frame.rs  tests/api.rs                            [FR]
crates/lar-zwave/src/serial/port.rs (signatures)                                   [F0]
                 (bodies)  tests/port.rs                                           [PT]
crates/lar-zwave/src/serial/link.rs (signatures)                                   [F0]
                 (bodies)  tests/link.rs                                           [LK]
crates/lar-zwave/src/cc/*.rs (types and signatures)                                [F0]
                 (bodies)  tests/cc.rs                                             [CC]
crates/lar-zwave/src/security/crypto.rs (signatures)                               [F0]
                 (bodies)  tests/crypto.rs  tests/fixtures/crypto/*                [CK]
crates/lar-zwave/src/security/s2.rs (signatures)                                   [F0]
                 (bodies)  tests/s2.rs                                             [S2]
crates/lar-zwave/src/security/bootstrap.rs (signatures)                            [F0]
                 (bodies)  tests/bootstrap.rs                                      [BS]
crates/lar-zwave/src/driver.rs (signatures; backup_nvm, include and exclude delegate)  [F0]
                 (bodies)  src/testing/mod.rs (SimNode)  tests/driver.rs           [DR]
crates/lar-zwave/src/backup.rs (signature)                                         [F0]
                 (body)  tests/backup.rs                                           [BK]
crates/lar-zwave/src/inclusion.rs (signatures)                                     [F0]
                 (bodies)  src/testing/join.rs  tests/inclusion.rs                 [IN]
crates/lar-zwave/tests/fixtures/real_capture.txt                                   [L1, committed by the orchestrator]
tools/mock-zwave/  Cargo.toml  src/main.rs (in full)  src/lib.rs (signatures)      [F0]
                   src/lib.rs (bodies)  src/stick.rs  src/pty.rs  tests/mock.rs    [MK]
tools/zwave-cli/   Cargo.toml  src/main.rs (clap definitions, dispatch to todo!()) [F0]
                   src/info.rs  src/backup.rs  src/keys.rs  src/watch.rs  src/port.rs  tests/cli.rs  [CL]
                   src/pair.rs (include, exclude)  tests/pair.rs                   [IN]
plugins/zwave/     Cargo.toml  src/config.rs (in full)  tests/schema.rs            [F0]
                   src/lib.rs (Stick seam, entity ids, skeleton)  src/fake.rs (in full)  [F0]
                   src/lib.rs (bodies)  src/mapping.rs  src/real.rs                [PL]
                   src/plugin_tests.rs  src/mapping_tests.rs                       [PL]
crates/lar/        Cargo.toml  src/plugins.rs                                      [F0]
                   tests/zwave_e2e.rs                                              [E]
dev/live-config/plugins/zwave.yaml  dev/live-config/automations/leak_alert.yaml    [E]
dev/live-config/automations/zwave_quiet_alert.yaml  dev/live-config/secrets.yaml.example  [E]
dev/ci-config/**  .github/workflows/ci.yml  budgets.toml  bench/BASELINE.md  docs/zwave.md  [E]
phase-5-plan.md §2, §17                                                            [the orchestrator]
```

### 5.3 `lib.rs` and `security/mod.rs` (F0 writes both in full)

```rust
// crates/lar-zwave/src/lib.rs
pub mod api; pub mod cc; pub mod security; pub mod serial;
mod backup; mod driver; mod inclusion;
#[doc(hidden)] pub mod testing;                       // SimNode: DR (mod.rs), IN (join.rs)
pub use driver::{Controller, ControllerConfig, ControllerInfo, Event, NodeInfo, NodeStats};
pub use inclusion::{Included, InclusionUi, Removed};
pub use security::bootstrap::GrantPolicy;
pub use serial::link::Timings;

/// A node id. Classic nodes are 1..=232; u16 leaves room for Long Range later.
pub type NodeId = u16;

/// The network's home id; `Display` prints 8 upper-case hex digits.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct HomeId(pub u32);

/// Why talking to the stick failed.
#[derive(Clone, Debug, thiserror::Error, PartialEq)]
pub enum Error {
    #[error("cannot open {path}: {reason}")]                      Open { path: String, reason: String },
    #[error("{0} is busy: another program has the stick open")]  Busy(String),
    #[error("the stick did not answer in time ({0})")]           Timeout(&'static str),
    #[error("the stick refused {0}")]                            Rejected(&'static str),
    #[error("unexpected data from the stick: {0}")]              Protocol(String),
    #[error("pairing failed: {0}")]                              Inclusion(String),
    #[error("the connection to the stick is closed")]            Closed,
}
```

```rust
// crates/lar-zwave/src/security/mod.rs
pub mod bootstrap; pub mod crypto; pub mod s2;

/// The S2 classes this phase uses (D63).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum SecurityClass { S2Unauthenticated, S2Authenticated, S2AccessControl }
impl SecurityClass {
    pub fn name(self) -> &'static str { /* "s2_unauthenticated" | "s2_authenticated" | "s2_access_control" */ }
    pub fn from_name(s: &str) -> Option<Self>;
}

/// A 128-bit network key; `Debug` prints `NetworkKey(…)`.
#[derive(Clone, PartialEq, Eq)]
pub struct NetworkKey([u8; 16]);
impl NetworkKey {
    pub fn from_hex(s: &str) -> Result<Self, KeyError>;   // exactly 32 hex digits, either case
    pub fn to_hex(&self) -> String;                       // only `zwave-cli keys` calls it, to write the file
    pub fn bytes(&self) -> &[u8; 16];
    pub fn generate(rng: &dyn Random) -> Self;
}

/// The keys Lar has; any may be missing.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Keys {
    pub s2_unauthenticated: Option<NetworkKey>,
    pub s2_authenticated: Option<NetworkKey>,
    pub s2_access_control: Option<NetworkKey>,
}
impl Keys { pub fn get(&self, class: SecurityClass) -> Option<&NetworkKey>; }

#[derive(Clone, Debug, thiserror::Error, PartialEq)]
pub enum KeyError { #[error("a network key must be exactly 32 hex digits")] Format }

/// Random bytes (D61). `SystemRandom` uses `ring`; tests use `FixedRandom`.
pub trait Random: Send + Sync + 'static { fn fill(&self, buf: &mut [u8]); }
pub struct SystemRandom;
#[doc(hidden)] pub struct FixedRandom { /* byte i of the stream is (seed + i) as u8 */ }
impl FixedRandom { pub fn new(seed: u8) -> Self; }
```

### 5.4 Frames and the Serial API (F0: signatures; FR: bodies)

```rust
// crates/lar-zwave/src/serial/frame.rs
pub const SOF: u8 = 0x01; pub const ACK: u8 = 0x06; pub const NAK: u8 = 0x15; pub const CAN: u8 = 0x18;

#[derive(Clone, Copy, Debug, PartialEq, Eq)] pub enum FrameType { Request, Response }
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Frame { pub kind: FrameType, pub func: u8, pub payload: Vec<u8> }
impl Frame {
    pub fn request(func: u8, payload: Vec<u8>) -> Self;
    /// SOF, LEN, type, func, payload, checksum (0xFF XOR every byte from LEN to the payload's end).
    pub fn encode(&self) -> Vec<u8>;
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Token { Ack, Nak, Can, Frame(Frame), /// A whole frame with a wrong checksum: answer NAK.
    BadChecksum }

/// Cuts the byte stream into tokens. Bytes that start nothing are skipped and counted.
#[derive(Default)] pub struct Decoder { /* … */ }
impl Decoder {
    pub fn push(&mut self, bytes: &[u8]);
    pub fn next_token(&mut self) -> Option<Token>;
    pub fn has_partial(&self) -> bool;       // LK drops a partial frame after 1,500 ms
    pub fn clear_partial(&mut self);
    pub fn skipped(&self) -> u64;
}
```

`src/api.rs` holds the function ids, `ALLOWED`, and one builder and one parser per function. Names and argument lists are binding; F0 picks the field names of the result types.

```rust
pub mod func { /* GET_SERIAL_API_INIT_DATA 0x02, APPLICATION_COMMAND_HANDLER 0x04, GET_CONTROLLER_CAPABILITIES 0x05,
   GET_SERIAL_API_CAPABILITIES 0x07, SERIAL_API_SETUP 0x0B, SET_RF_RECEIVE_MODE 0x10, SEND_DATA 0x13,
   GET_VERSION 0x15, MEMORY_GET_ID 0x20, NVM_BACKUP_RESTORE 0x2E, GET_NODE_PROTOCOL_INFO 0x41,
   APPLICATION_UPDATE 0x49, ADD_NODE_TO_NETWORK 0x4A, REMOVE_NODE_FROM_NETWORK 0x4B,
   BRIDGE_APPLICATION_COMMAND_HANDLER 0xA8 */ }

/// D62: the only functions the host ever sends.
pub const ALLOWED: &[u8] = &[0x02, 0x05, 0x07, 0x0B, 0x10, 0x13, 0x15, 0x20, 0x2E, 0x41, 0x4A, 0x4B];
```

| Builder | Parser (returns `Result<_, Error>`) |
|---|---|
| `get_serial_api_capabilities()` | `parse_serial_api_capabilities(&Frame) -> SerialApiCapabilities` (app version, manufacturer id, product type and id, the supported function ids) |
| `get_version()` | `parse_version(&Frame) -> Version` (library text such as "Z-Wave 7.21", library type) |
| `memory_get_id()` | `parse_memory_get_id(&Frame) -> (HomeId, NodeId)` |
| `get_controller_capabilities()` | `parse_controller_capabilities(&Frame) -> u8` |
| `get_init_data()` | `parse_init_data(&Frame) -> InitData` (API version, node ids from the bitmask, chip type and version) |
| `get_node_protocol_info(NodeId)` | `parse_node_protocol_info(&Frame) -> NodeProtocolInfo` (listening, frequently listening, basic, generic and specific class) |
| `setup_supported()` / `setup_rf_region()` / `setup_node_id_type_8bit()` | `parse_setup_supported -> Vec<u8>` / `parse_setup_rf_region -> u8` / `parse_setup_ok -> bool` |
| `set_rf_receive_mode(on: bool)` | `parse_rf_receive_mode(&Frame) -> bool` |
| `send_data(NodeId, payload: &[u8], tx_options: u8, callback_id: u8)` | `parse_send_data_response -> bool` (accepted); `parse_send_data_callback -> (u8, TxStatus)` |
| `nvm(NvmOp)`; `NvmOp::{Open, Read { offset, len }, Close}` (no write) | `parse_nvm(&Frame) -> NvmReply` (status, size or data) |
| `add_node(AddMode)`; `AddMode::{Any, Stop}` (high power and network-wide flags set) | `parse_add_node_status(&Frame) -> AddStatus` (ready, found, adding a slave with its node id and NIF, protocol done, done, failed) |
| `remove_node(RemoveMode)`; `RemoveMode::{Any, Stop}` | `parse_remove_node_status(&Frame) -> RemoveStatus` |
| none | `parse_application_command(&Frame) -> ApplicationCommand { source, rx_status, payload, rssi }`, for both 0x04 and 0xA8 |

D62 also means: the driver sets 8-bit node ids at every start if the stick lists that setup command, so every parser assumes 8-bit node ids.

### 5.5 The port and the link (F0: signatures; PT and LK: bodies)

```rust
// crates/lar-zwave/src/serial/port.rs   [PT]
/// An open serial port: raw, 115,200 8N1, exclusive (D60).
pub struct SerialPort { /* AsyncFd<OwnedFd> */ }
impl SerialPort { pub fn open(path: &Path) -> Result<SerialPort, Error>; }   // Busy if another program holds it
impl AsyncRead for SerialPort { /* … */ }
impl AsyncWrite for SerialPort { /* … */ }
```

```rust
// crates/lar-zwave/src/serial/link.rs   [LK]
/// D66's numbers; `Default` gives them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Timings { pub ack: Duration, pub frame: Duration, pub response: Duration, pub callback: Duration, pub retries: u8 }

/// What a request waits for after the ACK.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Expect {
    /// Nothing more. Later frames from the stick (pairing status) arrive on the unsolicited channel.
    AckOnly,
    Response,
    /// A response, then a request frame with the same function whose first byte is `callback_id`.
    /// A response whose first byte is 0 means "not accepted": the reply comes back with no callback.
    ResponseThenCallback { callback_id: u8 },
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reply { pub response: Option<Frame>, pub callback: Option<Frame> }

/// The task that owns the byte stream. Cheap to clone; requests queue and run one at a time.
#[derive(Clone)] pub struct Link { /* mpsc to the task */ }
impl Link {
    /// Starts the task. Every request frame from the stick that answers no pending request arrives on the receiver.
    pub fn spawn<S>(stream: S, timings: Timings) -> (Link, mpsc::Receiver<Frame>)
        where S: AsyncRead + AsyncWrite + Send + 'static;
    /// Refuses a function not in `api::ALLOWED` without writing anything.
    pub async fn request(&self, frame: Frame, expect: Expect) -> Result<Reply, Error>;
    /// Stops the task; pending requests get `Closed` and the receiver ends.
    pub async fn close(&self);
}
```

### 5.6 Command classes (F0: types and signatures; CC: bodies)

```rust
// crates/lar-zwave/src/cc/mod.rs (plus one file per class)
pub mod ids { /* BASIC 0x20, BINARY_SENSOR 0x30, DEVICE_RESET_LOCALLY 0x5A, SUPERVISION 0x6C,
   NOTIFICATION 0x71, BATTERY 0x80, WAKE_UP 0x84, ASSOCIATION 0x85, MULTI_CHANNEL_ASSOCIATION 0x8E,
   SECURITY_2 0x9F */ }
pub mod notification { /* HEAT 0x04, WATER 0x05, ACCESS_CONTROL 0x06, HOME_SECURITY 0x07, POWER_MANAGEMENT 0x08 */ }

/// A report this phase uses, after S2 and Supervision are removed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Report {
    Notification { kind: u8, event: u8, params: Vec<u8> },
    Battery { level: u8, low: bool },                 // 0xFF → level 0, low true
    WakeUpNotification,
    WakeUpInterval { seconds: u32, node: NodeId },
    Association { group: u8, nodes: Vec<NodeId> },    // plain and Multi Channel reports both map here
    BinarySensor { value: bool },
    Basic { value: u8 },
    DeviceResetLocally,
}
/// `Ok(None)`: a command this phase doesn't use.
pub fn parse(cmd: &[u8]) -> Result<Option<Report>, CcError>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SupervisionGet { pub session_id: u8, pub status_updates: bool, pub inner: Vec<u8> }
pub fn parse_supervision_get(cmd: &[u8]) -> Result<Option<SupervisionGet>, CcError>;
pub fn supervision_report_success(session_id: u8) -> Vec<u8>;
pub fn wake_up_no_more_information() -> Vec<u8>;
pub fn wake_up_interval_get() -> Vec<u8>;
pub fn wake_up_interval_set(seconds: u32, node: NodeId) -> Vec<u8>;
pub fn association_set(group: u8, nodes: &[NodeId]) -> Vec<u8>;
pub fn association_get(group: u8) -> Vec<u8>;
pub fn multi_channel_association_set(group: u8, nodes: &[NodeId]) -> Vec<u8>;
pub fn multi_channel_association_get(group: u8) -> Vec<u8>;
pub fn battery_get() -> Vec<u8>;
/// For `zwave-cli watch`: "door_open", "door_closed", "tamper", "leak", "underheat", "idle"…
pub fn event_name(kind: u8, event: u8) -> Option<&'static str>;

#[derive(Clone, Debug, thiserror::Error, PartialEq)]
pub enum CcError { #[error("command too short: {0}")] Short(&'static str), #[error("bad command: {0}")] Bad(String) }
```

### 5.7 Crypto (F0: signatures; CK: bodies)

```rust
// crates/lar-zwave/src/security/crypto.rs
pub fn aes_cmac(key: &[u8; 16], data: &[u8]) -> [u8; 16];
/// AES-128-CCM with a 13-byte nonce and an 8-byte tag: returns ciphertext || tag.
pub fn ccm_seal(key: &[u8; 16], nonce: &[u8; 13], aad: &[u8], plain: &[u8]) -> Vec<u8>;
pub fn ccm_open(key: &[u8; 16], nonce: &[u8; 13], aad: &[u8], sealed: &[u8]) -> Option<Vec<u8>>;

/// NIST SP 800-90A CTR_DRBG over AES-128, without a derivation function or reseeding. Redacting `Debug`.
pub struct CtrDrbg { /* key, v */ }
impl CtrDrbg {
    pub fn new(entropy: &[u8; 32], personalization: &[u8; 32]) -> Self;
    pub fn generate(&mut self, out: &mut [u8]);       // any length, so NIST's vectors fit
}

/// KeyCCM, the personalization string and KeyMPAN. Redacting `Debug`.
#[derive(Clone, PartialEq, Eq)]
pub struct DerivedKeys { pub ccm: [u8; 16], pub personalization: [u8; 32], pub mpan: [u8; 16] }
/// CKDF-NetworkKey-Expand.
pub fn network_keys(key: &NetworkKey) -> DerivedKeys;
/// CKDF-TempExtract then CKDF-TempExpand, from the ECDH secret and both public keys
/// (`including` = the controller's, `joining` = the node's; CK confirms the order).
pub fn temp_keys(shared: &[u8; 32], including: &[u8; 32], joining: &[u8; 32]) -> DerivedKeys;
/// CKDF-MEI-Extract then CKDF-MEI-Expand.
pub fn mix_entropy(sender_ei: &[u8; 16], receiver_ei: &[u8; 16]) -> [u8; 32];

/// A SPAN: the generator both sides use for the next nonce. Redacting `Debug`.
pub struct Span(CtrDrbg);
impl Span { pub fn new(mei: &[u8; 32], personalization: &[u8; 32]) -> Self; pub fn next_nonce(&mut self) -> [u8; 13]; }

/// An X25519 key pair from `ring`, used for one pairing.
pub struct KeyPair { /* ring EphemeralPrivateKey + public bytes */ }
impl KeyPair {
    pub fn generate() -> Result<Self, CryptoError>;
    pub fn public(&self) -> [u8; 32];
    pub fn agree(self, peer: &[u8; 32]) -> Result<[u8; 32], CryptoError>;
}
/// The PIN: the first 2 bytes of a public key as one number (shown as 5 digits).
pub fn dsk_pin(public: &[u8; 32]) -> u16;
/// The DSK: the first 16 bytes of a public key as 8 groups of 5 digits, "12345-…".
pub fn dsk_text(public: &[u8; 32]) -> String;

#[derive(Clone, Debug, thiserror::Error, PartialEq)]
pub enum CryptoError { #[error("X25519 failed")] X25519 }
```

### 5.8 S2 sessions (F0: signatures; S2: bodies)

```rust
// crates/lar-zwave/src/security/s2.rs
/// Which key a node's S2 frames use right now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyRef { Class(SecurityClass), Temp }

#[derive(Debug, PartialEq)]
pub enum Outcome {
    /// Decrypted: the inner command and the key that worked.
    Decrypted { key: KeyRef, plain: Vec<u8> },
    /// Send this back (a Nonce Report); nothing else happens.
    Reply(Vec<u8>),
    /// A Nonce Report made a SPAN for a frame Lar was holding or had sent: send this.
    Resend(Vec<u8>),
    /// A Nonce Report made a SPAN; nothing was waiting.
    SpanReady,
    /// An S2 command that is never encrypted (KEX Get/Report/Set/Fail, Public Key Report): pass it on.
    NotEncrypted(Vec<u8>),
    /// A duplicate, an unknown critical extension, or a frame too short to read.
    Ignored(&'static str),
    /// Could not decrypt; `reply`, if any, resyncs the node (a Nonce Report with SOS).
    Failed { reason: String, reply: Option<Vec<u8>> },
}
#[derive(Debug, PartialEq)]
pub enum Encapsulated { Frame(Vec<u8>), /// No SPAN yet: send this Nonce Get; the frame waits inside.
    NeedNonce(Vec<u8>) }

/// All S2 state of one node (Lar's controller, or a `SimNode` playing a sensor).
pub struct S2 { /* own id, home id, derived keys per class, temp keys per node, SPANs, last sequence numbers… */ }
impl S2 {
    pub fn new(own: NodeId, home: HomeId, keys: &Keys, rng: Arc<dyn Random>) -> Self;
    /// D63: a known class; plain reports from this node are dropped from now on.
    pub fn set_class(&mut self, node: NodeId, class: SecurityClass);
    pub fn class_of(&self, node: NodeId) -> Option<SecurityClass>;
    /// During pairing: use this key with `node` from now on. Forgets the node's SPAN.
    pub fn use_key(&mut self, node: NodeId, key: KeyRef);
    pub fn set_temp_keys(&mut self, node: NodeId, keys: Option<DerivedKeys>);
    /// Handles one Security 2 command (CC 0x9F) from `from`.
    pub fn receive(&mut self, from: NodeId, frame: &[u8]) -> Outcome;
    /// Encrypts `plain` for `to` with its current key.
    pub fn encapsulate(&mut self, to: NodeId, plain: &[u8]) -> Result<Encapsulated, S2Error>;
}
#[derive(Clone, Debug, thiserror::Error, PartialEq)]
pub enum S2Error { #[error("no key for node {0}")] NoKey(NodeId), #[error("payload too long")] TooLong }
```

### 5.9 S2 pairing (F0: signatures; BS: bodies)

A pure state machine, with no clock and no I/O. The caller (IN's `include`) carries out each `Action` and feeds back what happens, including timer expiry.

```rust
// crates/lar-zwave/src/security/bootstrap.rs
/// What Lar may grant (D63, D75).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GrantPolicy { pub pin: Option<u16>, pub allow_access_control: bool }   // redacting Debug for pin

#[derive(Clone, Copy, Debug, PartialEq, Eq)] pub enum Timer { /* the spec's TA1…TA5, TAI1… (BS confirms) */ }
pub enum Input<'a> {
    Start,
    /// A Security 2 command from the node: plain (from `Outcome::NotEncrypted`) or decrypted (with the key used).
    FromNode { plain: &'a [u8], key: Option<KeyRef> },
    TimerFired(Timer),
    SendFailed,
}
#[derive(Debug, PartialEq)]
pub enum Action {
    /// Send this S2 command to the node, plain (`key: None`) or encrypted with `key`.
    Send { plain: Vec<u8>, key: Option<KeyRef> },
    /// Tell the S2 layer which key to use with the node now, and the temp keys once known.
    UseKey(KeyRef),
    SetTempKeys(DerivedKeys),
    StartTimer(Timer, Duration),
    StopTimer(Timer),
    /// For the user: the DSK digits the node sent after the PIN block, to compare with its label.
    ShowDsk(String),
    Done { granted: Vec<SecurityClass> },
    Failed(String),       // after sending KEX Fail where the spec says to
}
/// The controller's side.
pub struct Including { /* … */ }
impl Including {
    pub fn new(own: NodeId, node: NodeId, keys: &Keys, policy: GrantPolicy) -> Self;
    pub fn step(&mut self, input: Input<'_>) -> Vec<Action>;
}
/// The sensor's side, for `SimNode` (IN's tests and E).
pub struct Joining { /* … */ }
impl Joining {
    pub fn new(own: NodeId, requested: Vec<SecurityClass>) -> Self;
    pub fn pin(&self) -> u16;                       // what the "label" says
    pub fn step(&mut self, input: Input<'_>) -> Vec<Action>;
    pub fn granted_keys(&self) -> Option<Keys>;     // after Done
}
```

### 5.10 The driver, backup and pairing (F0: signatures; DR, BK, IN: bodies)

```rust
// crates/lar-zwave/src/driver.rs   [DR]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ControllerConfig {
    pub port: PathBuf,
    pub keys: Keys,
    /// D63: known classes; others are learned by trying each key.
    pub security: BTreeMap<NodeId, SecurityClass>,
    pub timings: Timings,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ControllerInfo {
    pub home_id: HomeId, pub own_node: NodeId, pub library: String, pub chip: (u8, u8),
    pub manufacturer_id: u16, pub product_type: u16, pub product_id: u16, pub rf_region: Option<u8>,
    pub nodes: Vec<NodeInfo>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NodeInfo { pub id: NodeId, pub listening: bool, pub frequent_listening: bool, pub generic: u8, pub specific: u8 }
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NodeStats {
    pub id: NodeId, pub class: Option<SecurityClass>, pub last_heard: Option<tokio::time::Instant>,
    pub frames: u64, pub decrypt_failures: u64, pub plain_dropped: u64, pub replies_failed: u64,
}
/// One per frame from a node.
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    Report { node: NodeId, class: Option<SecurityClass>, report: Report },
    /// The node spoke, but there was no report to pass on (nonces, unused commands, dropped plain frames).
    Heard { node: NodeId },
    Undecryptable { node: NodeId, reason: String },
}

#[derive(Clone)] pub struct Controller { /* Arc<inner> */ }
impl Controller {
    /// Opens the port and runs the start-up sequence (card DR). Talks to no node.
    pub async fn open(cfg: ControllerConfig, rng: Arc<dyn Random>) -> Result<(Controller, mpsc::Receiver<Event>), Error>;
    /// The same over any byte stream: tests and `mock-zwave`.
    pub async fn open_stream<S>(stream: S, cfg: ControllerConfig, rng: Arc<dyn Random>)
        -> Result<(Controller, mpsc::Receiver<Event>), Error>
        where S: AsyncRead + AsyncWrite + Send + 'static;
    pub fn info(&self) -> ControllerInfo;
    pub async fn stats(&self) -> Vec<NodeStats>;
    /// D69; body in `backup::read_nvm` (BK).
    pub async fn backup_nvm(&self, progress: &(dyn Fn(usize, usize) + Send + Sync)) -> Result<Vec<u8>, Error>;
    /// D62, D65; body in `inclusion` (IN).
    pub async fn include(&self, policy: GrantPolicy, wait: Duration, ui: &dyn InclusionUi) -> Result<Included, Error>;
    pub async fn exclude(&self, wait: Duration, ui: &dyn InclusionUi) -> Result<Removed, Error>;
    /// Closes the port; the event receiver then ends.
    pub async fn close(&self);
}
```

```rust
// crates/lar-zwave/src/backup.rs   [BK]
pub(crate) async fn read_nvm(link: &Link, progress: &(dyn Fn(usize, usize) + Send + Sync)) -> Result<Vec<u8>, Error>;

// crates/lar-zwave/src/inclusion.rs   [IN]
/// Progress lines for the person pressing buttons: "Waiting for a device: press its button now", "Found node 9"…
pub trait InclusionUi: Send + Sync { fn status(&self, text: &str); }
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Included {
    pub node: NodeId, pub generic: u8, pub specific: u8, pub command_classes: Vec<u8>,
    pub granted: Vec<SecurityClass>, pub class: Option<SecurityClass>, pub dsk: Option<String>,
    pub lifeline: bool, pub wake_up_seconds: Option<u32>, pub battery: Option<u8>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Removed { pub node: Option<NodeId> }   // None: a device left that wasn't in this network
pub(crate) async fn include(/* the controller's link, S2 and event routing */) -> Result<Included, Error>;
pub(crate) async fn exclude(/* … */) -> Result<Removed, Error>;
```

### 5.11 `mock-zwave` (F0: `main.rs` in full and `lib.rs` signatures; MK: bodies)

```rust
#[derive(Clone, Debug)]
pub struct MockConfig {
    pub home_id: u32, pub own_node: u8, pub library: String, pub chip: (u8, u8),
    pub nodes: Vec<MockNode>, pub nvm: Vec<u8>, pub supports_node_id_setup: bool,
}
#[derive(Clone, Debug)]
pub struct MockNode { pub id: u8, pub listening: bool, pub generic: u8, pub specific: u8, pub nif: Vec<u8> }
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Fault { DropNextAck, NakNext, CanNext, CorruptNextChecksum, RejectNextSendData, FailNextSendDataCallback, SlowNextResponse(Duration) }
/// Answers SendData to a node: returns the frames that node sends back.
pub type Responder = Box<dyn FnMut(u8, &[u8]) -> Vec<Vec<u8>> + Send>;

#[derive(Clone)] pub struct MockStick { /* … */ }
impl MockStick {
    pub fn spawn(cfg: MockConfig) -> (MockStick, tokio::io::DuplexStream);
    pub fn spawn_pty(cfg: MockConfig) -> anyhow::Result<(MockStick, PathBuf)>;
    /// A node sends `payload` to the controller (function 0x04; `inject_bridge` uses 0xA8).
    pub async fn inject(&self, from: u8, payload: &[u8]);
    pub async fn inject_bridge(&self, from: u8, payload: &[u8]);
    pub fn set_responder(&self, node: u8, responder: Responder);
    /// The next AddNode(any) finds this node; the next RemoveNode(any) removes `id`.
    pub fn arm_join(&self, node: MockNode);
    pub fn arm_leave(&self, id: u8);
    pub fn sent(&self) -> Vec<(u8, Vec<u8>)>;               // SendData payloads, in order
    pub async fn wait_sent(&self, count: usize, timeout: Duration) -> Vec<(u8, Vec<u8>)>;
    pub fn functions(&self) -> Vec<u8>;                      // every function id the host sent, in order
    pub fn rf_on(&self) -> bool;
    pub fn node_id_bits(&self) -> u8;                        // starts at 16 to prove the driver sets 8
    pub fn fault(&self, fault: Fault);
    pub fn close(&self);                                     // as if the stick were unplugged
}
```

The binary: `mock-zwave --state FILE.json [--link PATH] [--chatter SECS]`. It opens a pseudo-terminal, prints `PTY <path>`, makes `--link PATH` a symlink to it (so a fixed config can name the port), and with `--chatter` sends a plain Battery Report from the first node every N seconds. The state file holds a `MockConfig` in JSON.

### 5.12 The plugin (F0: `config.rs` and `fake.rs` in full, `lib.rs` skeleton; PL: the rest)

`plugins/zwave.yaml`:

```yaml
port: /dev/cu.usbserial-5A490391011
keys:
  s2_access_control: !secret zwave_s2_access_control
  s2_authenticated: !secret zwave_s2_authenticated
  s2_unauthenticated: !secret zwave_s2_unauthenticated
quiet_after_hours: 25        # D71; per node too
outage_secs: 120
nodes:
  - {id: 9, name: Front door, kind: contact, security: s2_authenticated}
  - {id: 14, name: Kitchen sink, kind: leak, security: s2_authenticated, quiet_after_hours: 49}
```

```rust
// plugins/zwave/src/config.rs (F0 in full)
#[derive(Clone, Deserialize, JsonSchema)] #[serde(deny_unknown_fields)]
pub struct ZwaveConfig {
    pub port: String,
    #[serde(default)] pub keys: KeysConfig,                    // redacting Debug
    #[serde(default = "default_quiet")] pub quiet_after_hours: f64,
    #[serde(default = "default_outage")] pub outage_secs: u64,
    #[serde(default)] pub nodes: Vec<NodeConfig>,
}
#[derive(Clone, Default, Deserialize, JsonSchema)] #[serde(deny_unknown_fields)]
pub struct KeysConfig { pub s2_access_control: Option<String>, pub s2_authenticated: Option<String>, pub s2_unauthenticated: Option<String> }
#[derive(Clone, Debug, Deserialize, JsonSchema, PartialEq)] #[serde(deny_unknown_fields)]
pub struct NodeConfig { pub id: u16, pub name: String, pub kind: Kind, pub security: Option<Security>, pub quiet_after_hours: Option<f64> }
#[derive(Clone, Copy, Debug, Deserialize, JsonSchema, PartialEq, Eq)] #[serde(rename_all = "snake_case")]
pub enum Kind { Contact, Leak }
#[derive(Clone, Copy, Debug, Deserialize, JsonSchema, PartialEq, Eq)] #[serde(rename_all = "snake_case")]
pub enum Security { S2Unauthenticated, S2Authenticated, S2AccessControl }
/// Parses the keys; checks ids 2..=232 and unique, names non-empty with unique slugs, hours and seconds > 0.
pub fn validate(cfg: &ZwaveConfig) -> Result<lar_zwave::ControllerConfig, String>;
```

```rust
// plugins/zwave/src/lib.rs (F0: these items; PL: the bodies)
/// D67: one entity per role.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)] pub enum Role { Door, Tamper, Leak, Freeze, Battery }
pub fn entities_for(node: &NodeConfig) -> Vec<(EntityId, Role)>;    // F0 writes this in full

/// The seam to the driver; `real::RealStick` is the real one, `fake::FakeStick` the test one.
#[async_trait]
pub trait Stick: Send + Sync + 'static { async fn open(&self) -> Result<Opened, lar_zwave::Error>; }
pub struct Opened { pub info: lar_zwave::ControllerInfo, pub events: mpsc::Receiver<lar_zwave::Event>, pub control: Arc<dyn Control> }
#[async_trait]
pub trait Control: Send + Sync + 'static { async fn stats(&self) -> Vec<lar_zwave::NodeStats>; async fn close(&self); }

pub const ACTIONS: &[&str] = &["nodes"];
#[derive(Default)] pub struct Zwave { /* … */ }
impl Zwave { pub fn with_test_stick(stick: Arc<dyn Stick>) -> Self; }   // as `Deco::with_test_api`
#[async_trait] impl Integration for Zwave { /* domain "zwave"; bodies: PL */ }
```

`fake.rs` (F0 in full): `FakeStick` with a script of open results (`Ok` with an info and a test-held `mpsc::Sender<Event>`, or an `Error`), `opens()` counting calls, canned `stats`, and `closed()`.

### 5.13 `zwave-cli` (F0: clap definitions; CL and IN: bodies)

```
zwave-cli [--port PATH] info
zwave-cli [--port PATH] backup FILE [--force]
zwave-cli keys --secrets FILE
zwave-cli [--port PATH] watch [--secrets FILE] [--capture FILE] [--for DURATION]
zwave-cli [--port PATH] exclude [--wait DURATION]                                  (IN)
zwave-cli [--port PATH] include --secrets FILE [--no-pin] [--wait DURATION]        (IN)
```

Without `--port`, the CLI uses the only `/dev/cu.usbserial-*`, `/dev/cu.usbmodem*` or `/dev/serial/by-id/*` entry; with none or several, it stops and lists them. `--secrets` reads only `zwave_s2_*` lines with a small line parser (no YAML crate); it never echoes a value, even in an error.

---

## 6. Wave 0

### F0: Contracts and skeletons

- **Owns:** the [F0] files in §5.2.
- **Steps:**
  1. The workspace changes in §5.1; `cargo tree -d`; `cargo deny check`.
  2. `lar-zwave`: `lib.rs`, `security/mod.rs` and `serial/mod.rs` in full; every other module with its §5 signatures and `todo!()` bodies; the `Controller` methods `backup_nvm`, `include` and `exclude` delegating to `backup` and `inclusion`.
  3. `plugins/zwave`: `config.rs`, `fake.rs` and `entities_for` in full; the rest of `lib.rs` with `todo!()`.
  4. `tools/mock-zwave`: `main.rs` in full, `lib.rs` signatures. `tools/zwave-cli`: the clap definitions and `todo!()` per subcommand.
  5. `crates/lar`: the `zwave` feature and `plugins.rs` entries.
- **Tests:**
  - `tests/schema.rs`: a full example config parses; defaults are 25 h and 120 s; `validate` rejects ids 0, 1 and 233, a repeated id, two names with the same slug, an empty name, a key that is 31 or 33 hex digits or not hex, a negative or zero `quiet_after_hours`, `kind: door` and an unknown field; error texts name the field; `format!("{:?}", cfg)` contains none of the key text.
  - `NetworkKey`: hex round trip; `Debug` shows no key bytes; `FixedRandom` gives the same stream twice.
  - `entities_for`: a contact "Front door" gives `binary_sensor.front_door`, `binary_sensor.front_door_tamper` and `sensor.front_door_battery`; a leak "Kitchen sink" gives the 4 ids of D67.
  - `FakeStick`: scripted results come back in order; `opens()` counts.
  - `zwave-cli --help` lists the six subcommands; `plugins::compiled_in()` contains `zwave`.
- **Done when:** `cargo check --workspace --all-targets --all-features` and `cargo test --workspace --all-features` pass (tests that reach a `todo!()` are `#[ignore = "until card <X>"]`, listed in the report), and `cargo deny check` is clean.
- **Size:** about 900 lines, mostly declarations.

### L0: Before pairing (the orchestrator with Jim; any time before L1)

No Lar code, nothing restarted, and the HA VM stays off.

1. **Ring's steps.** Claude finds Ring's own instructions for adding and removing a Contact Sensor (2nd Gen) and a Flood & Freeze Sensor on a third-party Z-Wave hub (Ring's support site; Z-Wave JS's device database for the Ring products as a cross-check). Record in §2.2: which button or tab starts pairing or removal, and where the DSK label is.
2. **The PINs.** Jim checks that he can read the 5-digit PIN (the first block of the DSK) for each of the 7 sensors, on the sensor or its box. He doesn't send them to Claude; he types each one into `zwave-cli include` in L1. A sensor without a findable PIN is paired with `--no-pin` (S2 Unauthenticated, D63); Jim decides per sensor.
3. **Where each sensor is.** Jim lists the 5 doors and 2 leak locations. These become the `name`s in `plugins/zwave.yaml`.

---

## 7. Wave 1 (6 chunks; batch A: FR, CK, CC, PT; batch B: MK, PL)

### FR: Frames and the Serial API

- **Needs:** F0. **Owns:** `serial/frame.rs`, `api.rs` (bodies), `tests/frame.rs`, `tests/api.rs`.
- **Build:** §5.4. Take every layout from the Host API specification and cite the section.
- **Tests:**
  - GetVersion encodes to exactly `01 03 00 15 E9`.
  - The decoder gives `Ack`, `Nak`, `Can` for single bytes; one frame split across three `push` calls; two frames in one `push`; garbage before a SOF skipped and counted; a bad checksum gives `BadChecksum` and the next frame still decodes; a LEN below 3 is skipped.
  - Every builder's exact bytes; every parser on a frame built by hand from the specification's layout, plus one short frame that gives an error.
  - `parse_application_command` for 0x04 and 0xA8, with and without the RSSI byte.
  - Init data with nodes 1, 2, 5, 9 and 232 set in the bitmask.
  - `send_data` with callback id 7, and its callback with TX status OK and NO_ACK.
  - Add and remove status frames for each status in the specification.
  - A test that calls every builder and checks its function id is in `ALLOWED`, and that no builder exists for 0x42, 0x61 or 0x63.
- **Size:** about 600 lines.

### CK: Crypto

- **Needs:** F0. **Owns:** `security/crypto.rs` (bodies), `tests/crypto.rs`, `tests/fixtures/crypto/*`.
- **Build:** §5.7. CMAC and CCM through the crates; CTR_DRBG by hand over `aes`; the CKDF functions and constants from the S2 specification (cite the section); X25519 through `ring::agreement`.
- **Tests:**
  - CMAC: RFC 4493's four examples.
  - CCM: RFC 3610's packet vectors with an 8-byte tag and a 13-byte nonce (at least #1–#3); a changed tag or ciphertext byte makes `ccm_open` return `None`.
  - CTR_DRBG: at least two vectors from NIST CAVP's CTR_DRBG file, section "AES-128 no df", without prediction resistance or reseeding, with a 256-bit personalization string.
  - `network_keys`, `temp_keys` and `mix_entropy`: vectors from an outside source (Z-Wave JS's security tests, or `libs2`'s tests after the license check), cited in the fixture file. **If no outside vector exists for one of them, say so in the report;** the orchestrator decides, and L1's pilot pairing becomes the first independent check.
  - X25519: two `KeyPair`s agree on the same secret; `dsk_pin` and `dsk_text` on a fixed 32-byte array give the expected digits.
  - `Debug` of `CtrDrbg`, `DerivedKeys` and `Span` shows no bytes.
- **Size:** about 450 lines plus fixtures.

### CC: Command classes

- **Needs:** F0. **Owns:** `cc/*.rs` (bodies), `tests/cc.rs`.
- **Build:** §5.6. **Check every notification type and event code in D68 against the Alliance's list, and report any difference.**
- **Tests:**
  - Notification v8 reports: door open (0x06/0x16), door closed (0x06/0x17), tamper (0x07/0x03), tamper idle (0x07/0x00 with parameter 0x03), leak (0x05/0x02), under-heat (0x04 with its code); with and without event parameters and the sequence-number flag. A v1-only alarm report (type 0) gives `Ok(None)`.
  - Battery 0x64 → 100; 0xFF → 0 with `low: true`; 0x65 → `Bad`.
  - Wake Up Notification; Wake Up Interval Report with 43,200 s for node 1; Interval Set encodes 3 bytes of seconds and the node.
  - Association and Multi Channel Association Set/Get bytes; their Reports parse to the same `Report::Association`.
  - Supervision Get: session id from the low 6 bits, the status-updates bit, and the inner command; a length longer than the data gives `Short`. `supervision_report_success(5)` gives the exact bytes.
  - Binary Sensor v1 and v2 reports; Basic Set and Report; Device Reset Locally.
  - An unknown command class gives `Ok(None)`; each parser rejects a 1-byte command.
  - `event_name` for each code above.
- **Size:** about 500 lines.

### PT: The serial port

- **Needs:** F0. **Owns:** `serial/port.rs` (bodies), `tests/port.rs`.
- **Build:** D60. Open with `O_RDWR | O_NOCTTY | O_NONBLOCK | O_CLOEXEC`; exclusive; termios raw, 115,200, `CS8`, no parity, 1 stop bit, `CLOCAL | CREAD`, no `CRTSCTS`, `VMIN` 0 and `VTIME` 0; flush both queues. `AsyncRead`/`AsyncWrite` through `AsyncFd`, retrying on `WouldBlock`.
- **Tests** (a pseudo-terminal from `rustix::pty`, real time): bytes written on the master side are read through the port, and the other way; opening the same path twice gives `Busy`; a missing path gives `Open` naming it; after `open`, `tcgetattr` shows raw mode and 115,200. `open_live` (`#[ignore]`) opens and closes `ZWAVE_PORT`.
- **Size:** about 250 lines.

### MK: The mock stick

- **Needs:** F0. **Owns:** `tools/mock-zwave/src/lib.rs` (bodies), `src/stick.rs`, `src/pty.rs`, `tests/mock.rs`.
- **Build:** §5.11, with its own frame encoder and decoder (no `lar-zwave`). It ACKs every good frame from the host, waits for the host's ACK of its own frames (resending as the specification says), and answers 0x07, 0x15, 0x20, 0x05, 0x02, 0x41, 0x0B (supported list, RF region, node id type), 0x10, 0x2E (open gives the size, reads give chunks, close), 0x13 (response "accepted", then a callback with TX OK after 10 ms, then the responder's frames), 0x4A and 0x4B (the status sequence of the specification, using `arm_join` and `arm_leave`; "failed" if nothing is armed when the wait ends). Unknown functions are ACKed and recorded, with no answer.
- **Tests:** a host made of raw bytes (no `lar-zwave`) sends GetVersion and gets an ACK and a response with a correct checksum; SendData gets the response and a callback with the same id, then the responder's frame; `inject` reaches the host and the mock waits for the ACK; each `Fault` behaves as named; NVM reads return the configured bytes; `arm_join` and `arm_leave` give the right statuses and change the node list; `functions()` records the order; `spawn_pty` gives a path that opens.
- **Size:** about 650 lines.

### PL: The plugin

- **Needs:** F0. **Owns:** `plugins/zwave/src/lib.rs` (bodies), `src/mapping.rs`, `src/real.rs`, `src/plugin_tests.rs`, `src/mapping_tests.rs`.
- **Build:** `setup` validates the config and declares the entities of D67 and `zwave.nodes`. `run` follows D71: open with backoff; health `Ok` with D72's text; map events through `mapping.rs` (D68) and publish only changes; save last-heard times; a 60-second tick applies the quiet and outage rules; on cancellation, `close` within 1 s. `real.rs` wraps `lar_zwave::Controller` as `Stick` (tested in E).
- **Tests** (`FakeBackend`, `FakeStick`, paused time):
  1. Setup declares 3 entities for a contact node, 4 for a leak node, and the action.
  2. Door open → `binary_sensor.front_door` `on` with `device_class: door` and `node_id: 9`; closed → `off`.
  3. Tamper and tamper idle → `_tamper` `on`, `off`.
  4. Leak node: leak → `_leak` `on`; idle → `off`; under-heat → `_freeze` `on`.
  5. Battery 87 → `"87"` with `unit_of_measurement` and `state_class`; 0xFF → `"0"` with `low_battery: true`.
  6. A Binary Sensor Report on a contact node moves the door entity.
  7. A report from node 12, not in the config, publishes nothing; `zwave.nodes` lists it as not configured.
  8. Quiet: heard at t0; at 25 h minus 1 min still available; at the first tick after 25 h, all of that node's entities are `unavailable`; the next frame from it brings back the last known values.
  9. Outage: open fails → health `Down` within 1 s with the error text; after `outage_secs` every entity is `unavailable`; the third open succeeds (after waits of 1 s and 2 s) → health `Ok` and last known values back.
  10. The event stream ends → health `Down`, then reopen.
  11. Restart: a new plugin on the same backend; a node last heard 26 h ago goes `unavailable` at the first tick; a node heard 1 h ago publishes nothing until it speaks.
  12. Three `Undecryptable` in a row from node 9 → health `Degraded` naming "node 9 (Front door)"; its next report clears it.
  13. Device Reset Locally → health `Degraded` "node 9 (Front door) was reset at the device".
  14. Cancellation → `close` called, `run` returns `Ok` within 1 s.
  15. No key text in `Debug` of the plugin or in any health text.
- **Size:** about 700 lines.

---

## 8. Wave 2 (3 chunks: LK, S2, BS)

### LK: The link layer

- **Needs:** FR. **Owns:** `serial/link.rs` (bodies), `tests/link.rs`.
- **Build:** §5.5 and D66; confirm each number in the specification.
- **Tests** (`tokio::io::duplex` with a scripted peer, paused time, unless noted):
  1. Request → ACK → response: `Ok`.
  2. No ACK: resent after 1,600 ms + 100 ms, then + 1,100 ms, then + 2,100 ms; after the last try, `Timeout("ack")`.
  3. NAK → resent; CAN → resent after the wait.
  4. A response with a bad checksum → the link sends NAK; the peer resends; `Ok`.
  5. SendData: response, then the callback with the matching id; a callback with another id is logged and dropped.
  6. A response of 0 ("not accepted") → `Reply` with no callback, at once.
  7. An unsolicited 0x04 frame while a request waits → it goes to the receiver, and the request still completes.
  8. Two `request` calls at once run one after the other, in order.
  9. Garbage, then a good frame.
  10. Half a frame, 1,500 ms of silence, then a good frame → only the good frame arrives.
  11. A function not in `ALLOWED` → error, and nothing written.
  12. `close` or end of stream → a pending request gets `Closed`; the receiver ends.
  13. The first byte the link writes is a NAK.
  14. Real time, against `MockStick`: GetVersion round trip.
- **Size:** about 550 lines.

### S2: S2 sessions

- **Needs:** CK, CC. **Owns:** `security/s2.rs` (bodies), `tests/s2.rs`.
- **Build:** §5.8 and D64: the Message Encapsulation layout (sequence number, extension flags, extensions with their critical and "more" bits, SPAN extension with the sender's entropy, ciphertext, 8-byte tag), the additional authenticated data (sender, receiver, home id, length, sequence number, flags and unencrypted extensions), Nonce Get and Nonce Report (SOS, MOS, receiver entropy), duplicates, held frames and resends. Check how `libs2` and Z-Wave JS handle a frame that fails with an existing SPAN; the default here is a resync (Nonce Report with SOS), with no trying of later nonces.
- **Tests:** two instances, A (node 1) and B (node 9), with the same keys:
  1. B encrypts with no SPAN → `NeedNonce`; A receives it → `Reply` (Nonce Report, SOS); B receives that → `Resend`; A decrypts it with the right class; A replies; B decrypts.
  2. Restart: a new A gets B's next frame → `Failed` with a Nonce Report; B → `Resend`; the new A decrypts.
  3. The same frame twice → second `Ignored`, and the next frame still decrypts.
  4. Wrong key → `Failed`, no panic. A changed ciphertext byte → `Failed`.
  5. Key trial: A doesn't know B's class but has all three keys; B uses Authenticated → decrypted, and `class_of(9)` is `S2Authenticated`.
  6. An unknown critical extension → `Ignored`; an unknown non-critical one is skipped.
  7. `use_key(Temp)` with temp keys set on both sides: a round trip works; switching back to the class key forgets the SPAN (the next send gives `NeedNonce`).
  8. KEX Report and Public Key Report bytes come out as `NotEncrypted`.
  9. 10,000 random byte strings from `FixedRandom` into `receive` never panic.
  10. An outside vector, if CK or this card finds one: a published Message Encapsulation with known keys and entropy decrypts exactly.
- **Size:** about 650 lines.

### BS: S2 pairing

- **Needs:** CK. **Owns:** `security/bootstrap.rs` (bodies), `tests/bootstrap.rs`.
- **Build:** §5.9, both sides, from the S2 specification's bootstrapping section: KEX Get → KEX Report (requested keys, schemes, curves) → KEX Set (granted keys) → Public Key Reports both ways (the joining node hides its first 2 bytes when it asks for Authenticated or Access Control; the controller fills them from the PIN) → temp keys → KEX Set echo and KEX Report echo under the temp key → for each granted key, Network Key Get / Report / Verify (the Verify under the new key) / Transfer End → the node's final Transfer End. KEX Fail with the right code on every error. Timers from the specification (Z-Wave JS's inclusion timeouts as a cross-check). Grant rules from D63. The codecs for these S2 commands live in this file.
- **Tests** (an `Including` and a `Joining` stepped against each other; a small loop in the test passes `Send` actions across, encrypting with two `S2` instances when `key` is set):
  1. The node asks for Authenticated + Unauthenticated; the policy has the right PIN → `Done` with both granted on both sides, and `granted_keys()` equal to the controller's keys.
  2. Wrong PIN → the Network Key Verify or the echo fails → KEX Fail sent, `Failed` on both sides.
  3. `--no-pin` policy → only Unauthenticated granted; the node accepts.
  4. The node asks for Access Control but the policy doesn't allow it → not granted.
  5. The node's KEX Report lacks Curve25519 or KEX scheme 1 → KEX Fail with the matching code.
  6. Each timer fires at its step → KEX Fail and `Failed` (no panic, no further sends).
  7. The KEX Set echo differs from what was sent → `Failed`.
  8. `ShowDsk` carries the digits after the PIN block.
  9. `Debug` of `GrantPolicy` doesn't show the PIN.
- **Size:** about 750 lines. **The hardest card;** run it first in its wave.

---

## 9. Wave 3 (2 chunks: DR, BK)

### DR: The driver

- **Needs:** LK, S2, CC (and MK for tests). **Owns:** `driver.rs` (bodies), `src/testing/mod.rs`, `tests/driver.rs`.
- **Build:**
  - **Start-up order:** the link's NAK; Get Serial API Capabilities; Get Version; Get Controller Capabilities; Get Init Data; if the setup list has it, set 8-bit node ids and read the RF region; Memory Get Id (moved after the 8-bit switch on 2026-11-12: Jim's stick was left in 16-bit mode); radio on; Get Node Protocol Info for each node. Each failure names its step.
  - **Receiving** (D63–D65): S2 frames through `S2::receive`; sends its replies; Supervision Get → Supervision Report first, then the inner report; Wake Up Notification → the event, then No More Information; plain reports from a node with a known class are dropped and counted. Every frame from a node gives exactly one `Event`.
  - **Sending:** a queue of SendData with callback ids 1–255 (never 0); failures counted.
  - **`SimNode`** in `testing/mod.rs`: a sensor made of an `S2` instance and helpers to build its reports; `responder()` plugs it into `MockStick`.
- **Tests** (`MockStick` and `SimNode`, real time, short):
  1. `open`: `functions()` equals the start-up order above; `info()` matches the mock; node ids are 8-bit; the radio is on.
  2. A plain Battery Report from a node with no known class → `Report` with `class: None`.
  3. After a "restart" (fresh controller), node 9 sends a supervised door-open: Lar sends a Nonce Report; `SimNode` resends; `Report` with `S2Authenticated`; the Supervision Report `SimNode` decrypts is SUCCESS with the right session id.
  4. Wake Up Notification → the event, and `SimNode` decrypts `84 08`.
  5. A plain report from a node with a known class → `Heard`, not `Report`; `plain_dropped` is 1.
  6. A node with a different key → `Undecryptable` after the resync.
  7. A rejected SendData and a failed callback → counted; the loop goes on.
  8. `MockStick::close` → the event receiver ends within 1 s.
  9. Every function the mock saw is in `ALLOWED`.
  10. `open_live` (`#[ignore]`): open `ZWAVE_PORT`, print `info()`, close.
- **Size:** about 750 lines.

### BK: NVM backup

- **Needs:** LK (and MK for tests). **Owns:** `backup.rs` (body), `tests/backup.rs`.
- **Build:** D69: radio off → NVM open (size) → reads in the largest chunk the specification allows → close → radio on, in every exit path. Confirm the operation codes, offset width, chunk limit and end-of-data status in the specification and in Z-Wave JS's NVM backup code, and that the output is the same raw image Z-Wave JS writes.
- **Tests:** a 64 KiB patterned NVM comes back exactly; the radio is on afterwards; a rejected read half-way → error, close sent, radio on; `progress` rises to the total; the function order is 0x10 (off), 0x2E open, reads, close, 0x10 (on).
- **Size:** about 250 lines.

---

## 10. Wave 4 (2 chunks: IN, CL)

### IN: Pairing and removal

- **Needs:** DR, BS. **Owns:** `inclusion.rs` (bodies), `src/testing/join.rs`, `tests/inclusion.rs`, `tools/zwave-cli/src/pair.rs`, `tools/zwave-cli/tests/pair.rs`.
- **Build:**
  - `exclude`: RemoveNode(any) → statuses → Stop; reports which node left; `wait` limits the whole step.
  - `include`: AddNode(any) → found → adding (node id and NIF) → protocol done → Stop → done. If the NIF lists S2, run `bootstrap::Including`: carry out its actions through the driver's S2 layer and SendData, and route the node's S2 frames to it while pairing. Then the setup of D65: lifeline (Multi Channel Association if listed), Wake Up Interval Get and Set with the controller, Battery Get, No More Information. Return `Included`. If S2 pairing fails after the node joined, say: "node N joined without security; run `zwave-cli exclude`, then pair it again".
  - `SimNode` joining in `testing/join.rs`, using `bootstrap::Joining`.
  - `zwave-cli include`: reads keys from `--secrets` (refuses if missing); asks for the PIN on the terminal before starting (`--no-pin` skips it; `ZWAVE_PIN` in tests); prints each `InclusionUi` line; at the end prints the node, the granted classes, the DSK for checking, lifeline and wake-up results, and a YAML line for `plugins/zwave.yaml` with `id` and `security` (name and kind left for Jim).
  - `zwave-cli exclude`: prints which node left.
- **Tests** (`MockStick` with `arm_join`/`arm_leave` and `SimNode` joining):
  1. A contact sensor asking for Authenticated, right PIN → `Included` with node id, `S2Authenticated`, lifeline set (the `SimNode` saw the Association Set for group 1 → node 1), wake-up destination set, battery read; a door report afterwards decrypts.
  2. Wrong PIN → error with the "joined without security" text.
  3. `--no-pin` → `S2Unauthenticated`.
  4. Nothing pressed within `wait` → Stop sent, and an error saying nothing was found.
  5. `exclude` with `arm_leave(9)` → `Removed { node: Some(9) }`, and node 9 is gone from the mock's list.
  6. A Multi Channel Association node gets the Multi Channel Set.
  7. `zwave-cli include` over a pseudo-terminal with `ZWAVE_PIN`: prints the YAML line; never prints the PIN or a key.
- **Size:** about 750 lines.

### CL: `zwave-cli` info, backup, keys and watch

- **Needs:** DR, BK. **Owns:** `tools/zwave-cli/src/{info,backup,keys,watch,port}.rs`, `tests/cli.rs`.
- **Build:** §5.13.
  - `info`: the stick, library, chip, manufacturer and product ids, home id, own node, RF region, and one line per node (id, listening, device class in words where known).
  - `backup`: refuses an existing file without `--force`; writes mode 0600; prints the size and SHA-256.
  - `keys`: D70.
  - `watch`: one line per event (time, node, class, event name); with `--capture`, also each raw frame as a timestamped hex line; stops after `--for` or Ctrl-C.
  - Busy: "the stick is busy (is the Lar service running with the zwave plugin?)".
- **Tests** (`MockStick::spawn_pty`, real time): `info` shows the home id in hex and each node; `backup` writes the mock's bytes with mode 0600 and refuses to overwrite; `keys` appends three lines to a temp secrets file, keeps 0600, refuses a second run, and prints no key; `watch` prints a plain battery report, and a door event when given `--secrets` with test keys; `--capture` writes hex lines; port auto-choice on lists of names; the secrets parser takes quoted and unquoted values, skips other lines and comments, and never echoes a value in an error.
- **Size:** about 550 lines.

---

## 11. Wave 5 (E, and L1 with Jim)

### E: End to end, CI and footprint

- **Needs:** every agent card merged.
- **Owns:** `crates/lar/tests/zwave_e2e.rs`, `dev/live-config/plugins/zwave.yaml`, the two automations, `dev/live-config/secrets.yaml.example`, `dev/ci-config/**`, `.github/workflows/ci.yml`, `budgets.toml`, the Phase 5 section of `bench/BASELINE.md`, `docs/zwave.md`.
- **End-to-end test** (real time, under 60 s), modelled on `deco_e2e.rs`: `MockStick` on a pseudo-terminal with a contact node 9 and a leak node 14 (both `SimNode`s), `mock-ntfy`, and a config with the plugin, `leak_alert.yaml` and `quiet_after_hours: 0.001` for node 14.
  1. Start the real binary; wait for `READY`; `lar status` shows `zwave` ok.
  2. Door open → `lar states` shows `binary_sensor.front_door` `on` within 2 s.
  3. Leak → `mock-ntfy` gets a priority-5 message within 3 s.
  4. Node 14 stays quiet → its entities become `unavailable`.
  5. SIGTERM → exit 0 within 5 s. Start again → the next door event arrives (S2 resync), and `lar history` shows no `unknown` row at the restart.
  6. `MockStick::close` → health `down`.
  7. Every function the mock saw is in `ALLOWED`.
- **Live config:** `plugins/zwave.yaml` with the real port, the three `!secret` keys and an empty `nodes:` list with a commented example (filled in L1); the two automations of D73; `secrets.yaml.example` gains the three key names.
- **CI:** `mock-zwave --link` in `dev/ci-config` with `--chatter`, started by the workflow, so the footprint job measures with the plugin running.
- **Footprint** (Mac, quiet machine): `cargo xtask size`, `startup` and `idle --duration 10m` on `dev/ci-config`, plus one idle run without the `zwave` plugin to show its own cost against §3's 3 MB. `cargo bloat --crates` for `lar_zwave`, `lar_plugin_zwave`, `ccm`, `cmac` and `rustix`. If size grows past the 3 % ratchet, report and stop: the orchestrator decides with Jim.
- **`docs/zwave.md`:** the port, the keys, why `secrets.yaml` must be backed up with the NVM backup, pairing and removing with the plugin stopped, and the backup command.
- **Size:** about 400 lines plus measurements.

### L1: Pairing the sensors (the orchestrator with Jim)

- **Needs:** IN and CL merged, and L0. **About an hour of Jim's time.** The service keeps running; `plugins/zwave.yaml` is not installed yet (D74).
- **Steps:**
  1. `lsof` on the port shows nothing. `zwave-cli info` → record in §2.1 the library, chip, ids, home id, region and node list (**Z0's exit**). A 700-series chip with firmware below 7.17.2: stop and talk with Jim about a firmware update first.
  2. `zwave-cli backup "~/Library/Application Support/Lar/zwave-nvm-<home>-before.bin"`. Record the size and SHA-256 in §2.1.
  3. `zwave-cli keys --secrets "~/Library/Application Support/Lar/secrets.yaml"`. Check the mode is still 0600.
  4. **Pilot: one door sensor.** Jim runs `zwave-cli exclude` in the Terminal panel and does Ring's removal step on that sensor. Then `zwave-cli include --secrets …`, types its PIN, and does Ring's pairing step. Claude reads the output from the terminal. Then Claude runs `zwave-cli watch --secrets … --capture <scratchpad>/l1.capture` while Jim opens and closes that door. Record: the class granted, whether the report came in Supervision, the delay Jim saw, and anything the watch couldn't decode. **If anything fails, stop here;** the other 6 sensors are untouched.
  5. **The other six,** one at a time, the same way. For each leak sensor, Jim wets the probes (for example with a damp paper towel) and dries them. Tamper: open one sensor's cover once.
  6. **Restart check:** stop and start `watch`, open one door: the event still arrives.
  7. `zwave-cli backup "…/zwave-nvm-<home>-after.bin"`. Ask Jim to back up `secrets.yaml` together with it (D70).
  8. `info` again: any node left from the old network that didn't leave goes in §2.1 for Jim to decide (removing dead nodes is later).
  9. Write the node table (id, name, kind, class) into `dev/live-config/plugins/zwave.yaml`. Commit a short, anonymised excerpt of the capture as `crates/lar-zwave/tests/fixtures/real_capture.txt` (no keys; the home id replaced with `DEADBEEF`), and add a test that every frame in it parses. Delete the scratch copy.
  10. If a sensor sends something this phase doesn't handle (S0, Multi Channel, Transport Service), stop and write a small card for it.

---

## 12. Launch order

| Step | Start | When |
|---|---|---|
| 1 | F0 (and L0 with Jim, any time before step 8) | now |
| 2 | FR, CK, CC, PT | F0 merged |
| 3 | MK, PL | as slots free up in step 2 |
| 4 | BS first, then S2 and LK | CK merged (BS, S2 also need CC; LK needs FR) |
| 5 | DR, BK | LK, S2 and MK merged |
| 6 | IN, CL | DR (and BS for IN, BK for CL) merged |
| 7 | E | everything merged |
| 8 | L1 (orchestrator with Jim) | IN and CL merged, L0 done |

At most 4 agents at once. Each brief is §4 + §5 + the card, and starts with `git merge --ff-only main` and the card's own `CARGO_TARGET_DIR`.

---

## 13. Wave 6: Going live (main session with Jim)

Restart the service only between runs: not within 10 minutes of 00:00 (midnight tasks), 06:45 (Wakeup) or 19:30 (Bedtime).

1. **Upgrade the service.** Build `--release`; **`rm` `~/.local/bin/lar`, then copy** the new binary; `lar service install --config "…/Lar"` (steps in `docs/running-on-macos.md`).
2. **Install the config.** Copy `plugins/zwave.yaml` (with L1's node table) and the two automations into the live config; `lar check`; restart.
3. **First look.** `lar status` shows `zwave` ok with D72's text; `lar call zwave.nodes` shows 7 configured nodes and no surprises.
4. **Drills, once each:** every door open and closed (`lar history binary_sensor.<door>` shows both rows); one tamper; each leak sensor wet → the priority-5 ntfy push arrives on Jim's phone → dry.
5. **Restart drill.** Restart the service, then open one door: it reaches Lar within about a second (D64).
6. **Measure** with the real stick: `cargo xtask idle --duration 10m --config "…/Lar"` (service stopped for the run), added to `BASELINE.md` against Phase 4's live number and §3's limits.
7. **Write back to the main plan** (the next revision): the new phase numbers (D58) in §6 and the header; §7.1 with what was built, D58–D76 in short and the milestones done; §5.5 and §5.6 (the new crates, `serialport` rejected for its license, X25519 from `ring`); §3's numbers; §2 (the sensors report again); §4.6 (sensors on Lar, the alarm still Phase 8); §11 (Jim provides PINs, not keys; spare stick still optional); §10 (risks, with what was learned).

**Rolling back:** move `plugins/zwave.yaml` out and restart. The sensors stay paired to the stick with Lar's keys; going back to HA would mean pairing them again there.

---

## 14. Exit checklist

- [ ] Every agent card (F0, FR, CK, CC, PT, MK, PL, LK, S2, BS, DR, BK, IN, CL, E) merged; tests, clippy and `cargo deny check` clean, with no change to `deny.toml`.
- [ ] E's end-to-end test passes locally, and CI is green.
- [ ] L1: `info` listed the stick and its nodes; both NVM backups exist; all 7 sensors paired with S2; each tripped once in `watch`.
- [ ] Wave 6: each door, one tamper and each leak sensor passed the drill on the live service; the leak push arrived.
- [ ] The restart drill passed.
- [ ] Footprint with the real stick is in `BASELINE.md` and inside §3's budgets.
- [ ] The main plan is updated (wave 6 step 7).

---

## 15. What Jim needs to provide

- **For L0:** the 5-digit PIN for each sensor, found on the sensor or its box (typed by Jim in L1, never sent to Claude); the names of the 5 doors and 2 leak spots.
- **For L1:** about an hour: pressing each sensor's button for removal and pairing, typing PINs in the Terminal, opening each door, wetting each leak sensor. Then a backup copy of `secrets.yaml` with the NVM backup.
- **For wave 6:** the drills, and approval if the binary grows past the 3 % ratchet.
- **Not needed any more:** booting the HA VM, or the old keys and node cache from Z-Wave JS (main plan §11).

---

## 16. Risks

| Risk | Mitigation |
|---|---|
| S2 pairing is complex, and a bug means a sensor that can't report | BS tested side against side, CK against published vectors; L1 pairs **one pilot sensor first** and stops on any failure; KEX Fail codes are logged by name |
| A bug erases or corrupts the stick's memory | D62: no encoder exists for erasing or writing; pairing only from the CLI; NVM backups before and after; `mock-zwave` checks every function sent |
| A sensor's PIN can't be found | `--no-pin` pairs it with S2 Unauthenticated, still encrypted (D63); Jim decides per sensor |
| `secrets.yaml` is lost, so every sensor must be paired again | D70: back it up with the NVM backup; `docs/zwave.md` says so |
| A sensor won't leave the old network | Ring's factory reset makes it pairable; its old entry stays in the stick as a dead node until removing dead nodes is built (later). L1 step 8 lists such nodes |
| A sensor is too far away for pairing | Pairing works across the mesh (network-wide flag); otherwise bring the sensor near the Mac mini for pairing, then mount it again |
| The first event after a restart is lost if a sensor doesn't resend after the resync | D64 follows the standard recovery; the wave 6 restart drill checks it on the real sensors. If it fails: a small card to save SPAN state in `kv` |
| Ring's sensors send something unexpected (S0, Multi Channel, Transport Service) | L1 sees it before go-live (step 10) and gets a small card |
| A 700-series stick with old firmware locks up | L1 step 1 reads the version and stops below 7.17.2 |
| Going back to HA after the move | Rolling back means pairing again with HA; until a sensor is moved, HA's old setup still holds its old pairing |
| The new crates add too much size | E measures with `cargo bloat`; the 3 % ratchet stops it for a decision; X25519 comes from `ring` at no cost |
| Parallel agents fill the disk or the memory | At most 4 at once, one target directory each, deleted after merging, `df -h` before each batch |

---

## 17. Progress log

**2026-11-11:** drafted. Jim chose the sensors as the next phase and is fine re-pairing every Z-Wave device with Lar, so the plan generates new keys and pairs the sensors itself, and the HA VM stays off. The stick was found read-only from Claude's shell (§2.1). No code yet.

**2026-11-11/12:** every agent card (F0, FR, CK, CC, PT, MK, PL, LK, S2, BS, DR, BK, IN, CL, E) is built by Sonnet worktree agents and merged into `main`. L0 step 1 is done (§2.2). Decisions and fixes beyond the cards:

- **Extended NVM (0x3D) is allowed, read-only.** 700/800-series sticks can hold more than the 64 KiB that 0x2E's 16-bit offset reaches. `api.rs` has `nvm_ext` with no write form; `backup.rs` tries 0x3D first and falls back to 0x2E (as Z-Wave JS does). The mock answers both.
- **Serial port fix (orchestrator):** macOS returns 0 bytes from a quiet non-blocking tty read (VMIN 0), and the link took that as "closed", so `Controller::open` failed on a pty and would have on the real stick. CL found it. A 0-byte read now ends the stream only when a zero-timeout `poll` reports a hang-up (rustix's `event` feature, no new crate). Two tests in `tests/port.rs` cover both cases.
- **Wrong PIN fails at once:** IN sends KEX Fail 0x05 (Decrypt, checked in Z-Wave JS `shared.ts`) when the node's first frame under the temporary key doesn't decrypt, instead of waiting for TAI2 (240 s).
- **`driver.rs` keeps the network keys** (`Inner.keys`) so pairing can send them; IN's change, accepted.
- **Mock fixes:** Get Node Protocol Info sets the "specific class follows" bit (orchestrator); the pty descriptors are close-on-exec, so the spawned `lar` doesn't keep the pty open after `MockStick::close` (E).
- **No outside vectors** for `mix_entropy` or a full S2 encapsulation: Z-Wave JS has none, and libs2's are under Silicon Labs' MSLA (CK checked network-key expand and the temp-key steps against them locally, not committed). L1's pilot pairing is the first independent check.
- **Size:** the macOS release binary is 6,738,944 B, +4.13 % over Phase 4's (6,471,776 B), past the 3 % ratchet; Jim said raise it (2026-11-12), so `budgets.toml` has the new number. Startup and idle are in `bench/BASELINE.md` (Phase 5): the plugin costs about 65 KB of physical footprint and about 0.7 MB of settled RSS, but the run's RSS p50 is +40 % because macOS took the pages back later than in the run without `zwave`. Jim said raise the idle RSS baseline too (2026-11-12): it is now 13,336,576 B.
- **Ahead of the pairing session (2026-11-12):** L1 steps 1–3 done (§2.1: first contact, the start-up fix for a stick left in 16-bit node id mode, the "before" backup, keys). `zwave-cli watch --capture` now writes raw frames (`frame` lines with `wire=` and, after S2, `plain=` hex) besides `event` lines; `tests/capture.rs` checks every frame of `real_capture.txt` once L1 adds it. The release `zwave-cli` is installed at `~/.local/bin/zwave-cli`.

**Open for L1:** which freeze event the Flood & Freeze sensor sends (CC: Heat 0x0C/0x0D "rapid temperature fall" aren't mapped; Power Management 0x0A/0x0B "replace battery" aren't either); how to start Classic pairing on it (§2.2); whether the stick needs the soft reset Z-Wave JS does after a 7.x NVM backup (function 0x08, not allowed here); the two automations name `kitchen_sink` placeholders that L1 replaces.

**2026-11-12 evening (L1 and wave 6, first two sensors):** Jim paired the two garage doors; the other three doors and both leak sensors wait for a battery change.

- **Node 10, Garage side door** (pilot) and **node 11, Garage front door**: Ring Contact Sensor (2nd Gen), S2 Authenticated with the PIN, lifeline set, wake-up 43,200 s to Lar, battery 100 %. The DSK digits after the PIN block matched the label. Both had to be factory reset (the pinhole tap with `exclude` didn't bring them back), so their old entries stay in the stick as dead nodes: 7 old ids (2–7, 9) remain, of which 5 belong to the sensors not yet moved. Removing dead nodes is later (Z4).
- **What the sensors send** (`crates/lar-zwave/tests/fixtures/real_capture.txt`): every report is S2-encrypted inside Supervision. Door open is Home Security 0x07 event 0x02, door closed is 0x07 idle with parameter 0x02 (not Access Control 0x16/0x17 as D68 assumed; fixed in the plugin, commit e10b389, and in D68). Tamper is 0x07/0x03 and idle with parameter 0x03. Wake Up Notification follows a tamper. Node 11 sent System 0x09 event 0x04 (software failure, code 0xAD) once after its reset; it only counts as heard.
- **Restart (D64) passed twice:** a fresh `watch`, and the upgraded live service (19:40). The first frame each time didn't decrypt (no SPAN); the Nonce Report resync worked and the report arrived.
- **Backup after these two:** `zwave-nvm-CB1544AD-after-2-doors.bin`, 40,960 bytes, SHA-256 `0cc1630484b29edd3b50d669c9e198b79bb3671bcab7d24dbcf99388db30a85c`. The final "after" backup comes after the last sensor.
- **Go-live:** service upgraded at 19:40 (after the Bedtime window); `plugins/zwave.yaml` with nodes 10 and 11 and `zwave_quiet_alert.yaml` (the two doors) installed in the live config; `leak_alert.yaml` waits for the leak sensors. `lar status` shows `zwave ok`. Drill: both doors on/off and the side door's tamper on/off are in `lar history`. Local Network permission survived (Dysons reconnected).
- **Battery:** the Ring contact sensor's 70-minute heartbeat is a Battery Report: both garage doors reported 100 % about 70 minutes after their last activity (20:58 and 20:59). So the battery entities refresh on their own, and Lar needs no Battery Get at wake-up.
- **Left:** pair the other five (each: `exclude` + pinhole or factory reset, `include`, `watch`; the Flood & Freeze pairing button and its freeze event are still unconfirmed; that needs `plugins/zwave.yaml` moved out and a restart, D74), install `leak_alert.yaml` with the real leak entities, the leak push drill, the final "after" backup, the live idle measurement, and the main plan write-back.

**2026-11-13 (wave 6, first leak sensor):** the service runs the current `main` (f04d236, with the port close fix 425413d); upgraded at 16:32 in the same restart that moved `plugins/zwave.yaml` out.

- **Node 12, Kitchen sink:** Ring Flood & Freeze Sensor, factory reset (Setup button 10 s), then Classic pairing with the PIN: S2 Authenticated, lifeline set, wake-up 28,800 s to Lar, battery 100 %. **Solid blue LED means paired** on this model (not green as on the contact sensor). DSK after the PIN block: 26863-09448-27179-39733-27107-52991-15446.
- **What it sends:** leak is Water Alarm 0x05 event 0x02, dry is 0x05 idle with parameter 0x02; tamper (lid off) is Home Security 0x07/0x03, lid on is idle with parameter 0x03; a Battery Report follows each event. All S2 inside Supervision, as on the doors; D68's mapping covers them unchanged. The first frame after pairing didn't decrypt (no SPAN) and the resync worked. **Freeze is still unconfirmed** (no freezer test).
- **Go-live:** node 12 in `plugins/zwave.yaml` (`quiet_after_hours: 49`), `binary_sensor.kitchen_sink_leak` added to `zwave_quiet_alert.yaml`, `leak_alert.yaml` installed. Leak push drill passed. Jim asked for a clearer push: the title is now "💧 Water leak: Kitchen Sink" (or "🥶 Freeze warning: …") and the message names the place and the time; the place is the friendly name without " leak"/" freeze", title-cased.
- **Backup:** `zwave-nvm-CB1544AD-after-kitchen-sink.bin`, 40,960 bytes, SHA-256 `004146018e54fdc926aa8c218add7479f8a3ac112fe9e24d7b04e60f899518a7`.
- **Node 13, Water heater** (second Flood & Freeze, 16:52): same steps and the same blue LED; S2 Authenticated, lifeline, wake-up 28,800 s, battery 100 %. DSK after the PIN block: 52681-25023-18983-05394-36332-53589-47093. Five wet/dry cycles in `watch` gave the same Water Alarm codes as node 12. Added to `zwave.yaml`, `leak_alert.yaml` and `zwave_quiet_alert.yaml`; the leak push drill passed. Backup `zwave-nvm-CB1544AD-after-both-leak.bin`, SHA-256 `932415ad7654d12aaf3efd0cbc3a6cf31d45a9e2de2ac72deaa3a9ee94b4f4c8`.
- **Stale entities after a rename:** Jim first named node 13 "Master bathroom", then renamed it. Lar restores every saved state at start-up (`serve.rs`, `StateMachine::restore`) and nothing drops entities that no plugin declares, so the four `master_bathroom` entities stayed. Removed by hand (service stopped, rows deleted from `lar.db` `states`). Lar should drop, or mark `unavailable`, restored entities that no plugin declares: a follow-up.
- **Node 14, Front door** (Ring Contact Sensor Gen 2, 17:13): factory reset, S2 Authenticated, lifeline, wake-up 43,200 s, **battery 80 %**. DSK after the PIN block: 04768-15086-55578-31201-49133-56505-47953. Closed, bracket on, open and closed arrived with the garage doors' codes (the first frame, bracket off, didn't decrypt and wasn't resent); System 0x09/0x04 (0xAD) once after the reset, as node 11. Added to `zwave.yaml` and `zwave_quiet_alert.yaml`. Backup `zwave-nvm-CB1544AD-after-front-door.bin`, SHA-256 `0fb2fe70caf3c832457f840a93da23b214fc104a2d2a8deca8c220251c6051d9`.
- **`zwave-cli` fix:** the first front door try was cut off by closing its terminal, which left the stick in pairing mode; the next `include` then got "failed" from the stick at once ("the stick could not add the device"). `include` and `exclude` now end both modes before they start, and end their mode after a "failed" status (`inclusion.rs`).
- **Node 15, Master sliding door** (Ring Contact Sensor Gen 2, 19:09): factory reset, S2 Authenticated, lifeline, wake-up 43,200 s, battery 100 %. DSK after the PIN block: 04560-46648-21471-33211-63882-61088-08944. Two idle reports decrypted after pairing; Jim skipped the open/close test (same model as nodes 10, 11, 14). Added to `zwave.yaml` and `zwave_quiet_alert.yaml`; plugin back on at 19:10, before the Bedtime window. Backup `zwave-nvm-CB1544AD-after-master-slider.bin`, SHA-256 `12bfd8805a2ad4a05ccce57ddfc528dacc921b363ed73ed551c2eab8d708b56a`.
- **Node 16, Family sliding door** (Ring Contact Sensor Gen 2, 19:16): factory reset, S2 Authenticated, lifeline, wake-up 43,200 s, battery 100 %. DSK after the PIN block: 51829-49823-46686-46101-53565-15814-56417. No open/close test (same model). Added to `zwave.yaml` and `zwave_quiet_alert.yaml`; plugin back on at 19:17, before the Bedtime window.
- **All seven sensors are on Lar.** Final "after" backup: `zwave-nvm-CB1544AD-after-all-7.bin`, 40,960 bytes, SHA-256 `7faa5eb567ed14e546c69d0c776571ee73038aa15dee2c50bd2224fed8a1fcb4`. The old ids 2–7 and 9 stay in the stick as dead nodes until removing dead nodes is built (Z4).
- **Kitchen window** (an eighth contact sensor Jim found): pairing gave up, the sensor seems dead; skipped. If it comes back, it pairs with the same steps.
- **Wave 6 step 6 (live idle):** 19:42–19:52, a copy of the live config with every real device: RSS p50 / max 15.96 / 17.84 MB, physical footprint 6.57 MB, CPU 0.10 %. In `bench/BASELINE.md` ("Live idle run with every real device"); baselines unchanged.
- **Wave 6 step 7:** main plan revision 10 written (Phases 4 and 5, the new phase numbers).
- **Left:** the freeze event (a freezer test); merging the stale-entity fix (branch `claude/remove-stale-entities`).
- **2026-11-22: the stick's radio froze.** Every sensor was last heard 2026-11-21 between 14:36 and 15:31 PST, then nothing. The port stayed open, there was no USB disconnect or sleep, and Lar logged no error; the doors went `unavailable` 25 hours later. A service restart: the stick answered its start-up, but a door open and close gave 0 frames. Unplugging the stick for 10 s and plugging it in again fixed it at once (master sliding door heard at 17:13). D125 adds the silence check and a Soft Reset.
