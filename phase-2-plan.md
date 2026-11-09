# Lar Phase 2: implementation plan (Dyson heaters off in the morning)

*Companion to [rust-home-hub-plan.md](rust-home-hub-plan.md) (revision 7, "the main plan") and [phase-1-plan.md](phase-1-plan.md) ("the Phase 1 plan"), whose code this builds on. Covers Phase 2 only (main plan §4.2 and §6). Drafted 2026-11-08. The work is cut into small, parallel chunks, each one a Sonnet subagent can finish on its own. Status: waves 0–4 (agent cards) merged on 2026-11-08; L0 and wave 5 (with Jim) not started. See §15.*

---

## 1. What Phase 2 delivers

Main plan §6: *"`dyson` plugin over local MQTT (§4.2); setup page and import of HA's credentials; Wakeup 06:45 moves to Lar with a confirm-and-alert step, plus Bedtime's heater steps."* Exit: *"Wakeup turns both heaters off once on Lar, with HA's copy off; then keep an eye on the following mornings."*

In one line: Lar talks to both Dyson 455 heaters directly over the home network, shows and controls them in the web UI and the CLI, and takes over HA's "Wakeup" at 06:45. It turns both heaters off, confirms they report off within about 2 minutes, and sends an ntfy alert if either is still on. Bedtime's heater steps at 19:30 move too.

### 1.1 What "done" means

- Both Dysons appear in Lar with live state (fan, heater, night mode, temperature, humidity, air quality, tilt, connection) and can be controlled from the web UI and `lar call`.
- `wakeup.yaml` (§5.8) turned both heaters off once on Lar, with HA's Wakeup turned off. The trace is in the UI and the push arrived.
- Bedtime's heater steps ran once on Lar, unless Jim drops them.
- Footprint with the real Dysons and Home Connect connected is measured and inside main plan §3.
- **No new third-party crate** (D15).

### 1.2 Decisions this plan makes

Numbering continues from the Phase 1 plan's D1–D14, so the main plan can cite both without clashes. Wave 5 writes them back into the main plan.

| # | Decision | Why |
|---|---|---|
| D15 | **Lar gets its own small MQTT client, `lar-mqtt`, instead of `rumqttc`.** It speaks MQTT 3.1 and 3.1.1, QoS 0 and 1, plain TCP. | libdyson, the library behind HA's Dyson integration and proven on Jim's 455s, connects with **MQTT 3.1** (`MQIsdp`, level 3). `rumqttc` 0.25 speaks only 3.1.1 and 5. The Dyson needs a tiny subset of MQTT (connect, subscribe, publish, ping), which costs a few hundred lines and no new crates. `rumqttc` would add `flume`, `log`, `fixedbitset` and `tokio-stream`. TLS for LG's AWS IoT (Phase 5) and broker features for Mosquitto (Phase 6) can be added to `lar-mqtt` later; `tokio-rustls` is already in the tree through `reqwest`. |
| D16 | **One persistent connection per Dyson.** 60 s MQTT keep-alive, an environment poll every 30 s (as HA does), a silence watchdog (no Dyson message for 3 poll intervals, at least 90 s, means reconnect), and reconnects backing off from 1 s, doubling to 60 s, with ±20 % jitter. An action aimed at a disconnected Dyson wakes the loop and waits up to 10 s for it to connect (**connect on demand**). | Live temperatures are needed in Phase 5 (the shade automation). Connect on demand means a connection that dropped overnight doesn't wait out its backoff at 06:45. |
| D17 | **Entities and actions copy HA's `dyson_local` integration** (ha-dyson): the same entity shapes, `hvac_mode` rules, and temperature conversions (`273` for target temperatures, `273.15` for the measured one). | YAML ported from HA behaves the same in Lar, and the same target number gives the device the same value. |
| D18 | **"Heater off" is confirmed by a positive state:** `off` or `cool`, never "not `heat`". | An unreachable heater is `unavailable`, which is also "not heat". This is Phase 1's D4 lesson: an unknown state must never look like success. |
| D19 | **An action returns once the Dyson's broker acknowledges it** (PUBACK for the `STATE-SET`, sent with QoS 1 as libdyson does), not once the state changes. Automations confirm with `wait_template`. An action aimed at several entities tries every target, then fails naming each one that failed. | One offline heater must not stop the other from turning off. The device's own state report is the real confirmation. |
| D20 | **Health:** `Ok` when every Dyson is connected; `Degraded("reconnecting to Office")` during the first 2 minutes of an outage; then `Down("Office: <reason>")`. | Phase 1's monitor alerts only on `Down` lasting `plugin_down_after` (10 min) and ignores `Degraded`. With this rule one unreachable heater produces an alert after about 12 minutes, and a recovery message after. |
| D21 | **Credentials come from `lar import dyson`**, reading HA's `dyson_local` config entries (serial, credential, product type, name, host) or the Dyson's Wi-Fi sticker (credential = base64 of the SHA-512 of the Wi-Fi password, as libdyson computes it). The file it writes is `plugins/dyson.yaml` with an import header; credentials go to `secrets.yaml`. `lar dyson login` (MyDyson cloud) stays "later". | No cloud account is needed. The settings form can't draw a list of devices, so the UI edits this file as text, which Phase 1 already supports. |
| D22 | **Each Dyson's host is required.** No mDNS discovery yet. | HA finds a Dyson by zeroconf when its entry has no host; Lar has no mDNS until later. `lar import` takes `--host` for entries without one, and Jim reserves the two IPs in the Deco app. |
| D23 | **The web UI gains a generic entity page with controls**, built from the entity's domain, its owner's actions and HA-style attributes (`hvac_modes`, `preset_modes`, `options`, `min_temp`, …). Still no JavaScript. | It serves every plugin, not just the Dyson, and satisfies "controllable from the web UI". |
| D24 | **`lar states [prefix]`** prints entity states. Control from the CLI is the existing `lar call`. | Main plan §4.2 asks for CLI control; reading state from the CLI was missing. |
| D25 | **The temperature unit is a plugin setting** (`temperature_unit: celsius | fahrenheit`, default `celsius`). Jim's file says `fahrenheit`. | Lar has no global unit system yet; that's Phase 6. |
| D26 | **Only product type 455 (Pure Hot+Cool Link) is supported.** `455A` is read as `455`, as libdyson does. Other models are a clear config error. | It's what Jim has. Other models use different fields (`fpwr`, `auto`, …). |
| D27 | **Entities are exactly main plan §4.2's list.** Filter life, focus mode, continuous monitoring and the sleep timer are left out. | Each is a few lines later; Phase 2 stays narrow. |

### 1.3 Out of scope

`lar dyson login`, mDNS discovery, other Dyson models, the entities D27 leaves out, the "Close shade if room cool" automation (Phase 5), Bedtime's light steps (HA keeps them until Phase 5), LG ThinQ and Pushover (Phase 5), HomeKit, TLS for MQTT, MQTT QoS 2, MQTT 5, retained-message handling, and a long-lived API token (so HA still can't read Lar's states).

---

## 2. Findings (2026-11-08)

### 2.1 HA today

What the main plan says (§4.2): **Wakeup at 06:45 turns both heaters off**; **Bedtime at 19:30** has heater steps and light steps; **"Close shade if room cool"** reads a Dyson temperature and stays on HA until Phase 5.

Not read for this draft: the exact YAML of Wakeup and Bedtime, the Dyson device names, and HA's Dyson entity ids. **Wave 0 step L0.1 records them here** before card G starts:

**Recorded by L0.1 on 2026-11-08** (read through HA's REST and WebSocket APIs; device steps rewritten with entity ids):

```yaml
# automation.turn_off_heaters, shown as "Wakeup" (config alias "Turn off heaters"), id 1764821868809
triggers:
  - trigger: time
    at: "06:45:00"
    weekday: [sun, mon, tue, wed, thu, fri, sat]
conditions: []
actions:
  - action: fan.turn_off            # device action on fan.evelyn
    target: { entity_id: fan.evelyn }
  - action: fan.turn_off            # device action on fan.office
    target: { entity_id: fan.office }
mode: single

# automation.bedtime, "Bedtime", id 1764905600490
triggers:
  - trigger: time
    at: "19:30:00"
    weekday: [sun, mon, tue, wed, thu, fri, sat]
conditions:
  - condition: state                # disabled in HA
    entity_id: binary_sensor.adult_is_home
    state: "on"
    enabled: false
actions:
  - action: fan.turn_on             # heater step: Evelyn's Dyson on
    target: { entity_id: fan.evelyn }
  - action: cover.close_cover       # disabled in HA
    target: { entity_id: cover.evelyn_shade }
    enabled: false
  - action: light.turn_on
    target: { entity_id: light.evelyn }
    data: { brightness_pct: 1 }
  - action: switch.turn_on          # heater step: Evelyn's night mode on
    target: { entity_id: switch.evelyn_night_mode }
  - action: light.turn_on
    target: { entity_id: light.night }
    data: { brightness_pct: 1 }
mode: single
```

- **The Dysons:** two `dyson_local` devices, both model `455`. Their device names are **"Evelyn"** and **"Office"**, each renamed "Heater" by the user. So the ids are `climate.evelyn`, `fan.evelyn`, `switch.evelyn_night_mode`, `sensor.evelyn_temperature`, and the same with `office`. Lar's device names are therefore `Evelyn` and `Office`, which give the same ids. §5.8 and `wakeup.yaml` were patched from the guessed `climate.evelyn_s_room`.
- **Wakeup turns the devices off** (`fan.turn_off`, which is `fmod OFF`), not just the heat. Lar's `climate.set_hvac_mode: off` sends the same `fmod OFF` (§5.4), so §5.8 keeps it; its confirm step still accepts `cool` (D18).
- **Bedtime's heater steps** are only Evelyn's: `fan.turn_on` (fan on, keeping its last heat mode) and night mode on. They don't turn heat on explicitly, so §11 step 6's `bedtime_heaters.yaml` needs no heat confirm. A simple confirm that `fan.evelyn` is `on` is enough.
- **"Close shade if room cool"** triggers on `climate.evelyn`'s `current_temperature` dropping below 68 (°F) and closes `cover.evelyn_shade` (Lutron Caséta). It stays on HA until Phase 5.
- At reading time, `sensor.office_temperature` and `sensor.office_humidity` were `unknown` (Office's continuous monitoring is off), while Evelyn's read 69.2 °F and 66 %. Lar's `unknown` with `dyson_value` (§5.4) covers that.

### 2.2 The Dyson 455 protocol

Sources, read for protocol facts only (no code copied): **libdyson** (Apache-2.0; a clone is at `~/github/libdyson`, upstream `shenxn/libdyson`; HA uses the `libdyson-wg` fork) and **ha-dyson** (`libdyson-wg/ha-dyson`, `custom_components/dyson_local`).

- **Product type 455** is the Pure Hot+Cool Link (HP02). Its Wi-Fi SSID may say `455A`; MQTT always uses `455`.
- **Broker** on the device: TCP port 1883, no TLS. libdyson connects with **MQTT 3.1** (protocol name `MQIsdp`, level 3), clean session, username = the serial, password = the credential, and a random client id. MQTT 3.1 allows client ids of at most 23 characters; an openHAB user got "identifier rejected" from a 455.
- **Topics:** subscribe to `455/<serial>/status/current` at QoS 0; publish to `455/<serial>/command`.
- **Requests** (QoS 0): `{"msg":"REQUEST-CURRENT-STATE","time":"2026-11-08T14:45:00Z"}` and `{"msg":"REQUEST-PRODUCT-ENVIRONMENT-CURRENT-SENSOR-DATA","time":"…"}`. `time` is UTC, formatted `%Y-%m-%dT%H:%M:%SZ`.
- **Commands** (QoS 1): `{"msg":"STATE-SET","time":"…","mode-reason":"LAPP","data":{"hmod":"OFF"}}`.
- **Replies** on the status topic:
  - `CURRENT-STATE`: `product-state` holds plain strings, `{"fmod":"FAN", …}`.
  - `STATE-CHANGE`: `product-state` values are `[old, new]` pairs, `{"hmod":["HEAT","OFF"], …}`. libdyson replaces its whole state with each one, so devices appear to send every field; Lar merges, which is right either way.
  - `ENVIRONMENTAL-CURRENT-SENSOR-DATA`: `data` holds plain strings.
  - Any other `msg` is ignored.
- **Fields Lar uses:**

  | Field | Meaning | Values |
  |---|---|---|
  | `fmod` | fan mode | `FAN`, `AUTO`, `OFF` (OFF = the device is off) |
  | `fnsp` | fan speed | `0001`–`0010`, or `AUTO` |
  | `oson` | oscillation | `ON`, `OFF` |
  | `nmod` | night mode | `ON`, `OFF` |
  | `hmod` | heat mode setting | `HEAT`, `OFF` |
  | `hsta` | heating right now | `HEAT`, `OFF` |
  | `hmax` | target temperature | kelvin × 10, four digits: `2950` = 295.0 K |
  | `tilt` | tipped over | `OK`, `TILT` |
  | `tact` (environment) | room temperature | kelvin × 10, or `OFF`, `INIT`, `FAIL` |
  | `hact` (environment) | humidity, % | `0045`, or `OFF`, `INIT`, `FAIL` |
  | `pact` (environment) | particulates index | `0002`, or `OFF`, `INIT`, `FAIL` |
  | `vact` (environment) | VOC index | `0001`, or `OFF`, `INIT`, `FAIL` |

- **libdyson's commands for the 455:** turn on `fmod: FAN`; turn off `fmod: OFF`; speed `fmod: FAN, fnsp: "%04d"`; auto `fmod: AUTO`; oscillation `oson`; night mode `nmod`; heat on `hmod: HEAT`; heat off `hmod: OFF`; heat target `hmod: HEAT, hmax: "%04d"` of kelvin × 10, valid from 274 to 310 K.
- **HA's entity semantics (ha-dyson):**
  - The climate's `hvac_mode` is `off` when the device is off, `heat` when `hmod` is `HEAT`, otherwise `cool`.
  - `set_hvac_mode(off)` turns the device off. `heat` and `cool` turn it on if needed, then set heat mode on or off.
  - `set_temperature(t)` calls `set_heat_target(t + 273)`. The target shown is `hmax / 10 − 273`; the room temperature shown is `tact / 10 − 273.15`, rounded to 0.1. Range 1–37 °C.
  - `turn_on` and `turn_off` set `fmod` to `FAN` and `OFF`.
  - Sensors for a Link device: temperature, humidity, "Air Quality Index" (`pact`), "Volatile Organic Compounds Index" (`vact`), and filter life.
  - HA requests environment data every 30 s.
- **HA's config entry** (`.storage/core.config_entries`, domain `dyson_local`): `data` has `serial`, `credential`, `device_type`, `name` and `host`. `host` may be empty, and HA then finds the device by zeroconf (`_dyson_mqtt._tcp.local.`). Cloud-account entries have `auth` and `region` instead.
- **Wi-Fi sticker:** the SSID is `DYSON-<serial>-<type>`, and the credential is base64 of SHA-512 of the Wi-Fi password. libdyson's test vector: SSID `DYSON-SZ1-AU-MMZ2666D-455A` with password `sgrjjnsk01` gives serial `SZ1-AU-MMZ2666D`, type `455`, and credential `sJKBwMhAGU9nAfdiHh4cXXCAm2E+YYPXGU6xp1NFcxX86f7NcRzs75QwCreZKt1SF1dQ9JoCrgj1bSsduaDcZA==`.

### 2.2.1 Found on the real devices (wave 5, 2026-11-08)

- **A 455 ignores night mode while it is off.** `STATE-SET {"nmod":"ON"}` with `fmod OFF` is acknowledged (PUBACK) but changes nothing, and the next `CURRENT-STATE` still says `nmod OFF`. With the fan on, the same command works within a second. Bedtime turns the fan on before night mode, so `bedtime_heaters.yaml` must keep that order and confirm with a `wait_template` that `switch.evelyn_night_mode` is `on`. Per D19, `switch.turn_on` reports success at the PUBACK, so only the state shows the miss. (Not yet decided: `command` could add `fmod FAN` to night-mode commands when the device is off, or fail clearly.)
- **A 455 takes at most three MQTT clients.** With HA, Lar and one probe subscriber connected, a fourth connection got CONNACK 3 ("server unavailable"). HA plus Lar fit, with one slot left over, so any extra probe while both run must use at most one connection.
- `climate.set_hvac_mode: off` (Wakeup's command) turned Evelyn off within a second, seen by both Lar and HA.

### 2.3 Phase 1 facts that shape this plan

- D1's entity routing lets `dyson` declare `switch.turn_on` next to `home_connect`.
- The Dysons are known from config, so their entities are declared in `setup` (no `add_entities`).
- The monitor alerts only on `Down`, after `plugin_down_after`; hence D20.
- The settings form generator (`lar-api/src/ui/form.rs`) can't draw a list of objects. A plugin whose schema has one gets the text editor; hence D21.
- The UI has no entity controls, and its status page lists entity ids as plain text; hence D23.
- `lar call` and `ClientArgs` (`--config` or `LAR_CONFIG`) exist; `cli.rs` has the HTTP helpers.
- The API token is regenerated on every start, so HA can't poll Lar with a fixed token (it matters only for §14's single-connection fallback).
- **Lesson from Phase 1:** parallel worktree agents must not share one `CARGO_TARGET_DIR` (§3.3).

### 2.4 To check live in wave 0 (L0)

1. Does each 455 accept MQTT 3.1? And 3.1.1? (`lar-mqtt` speaks both; this sets the default.) **Both work on both devices (2026-11-08, L0.3)**, so the default stays 3.1, as HA uses.
2. Does a 455 accept a **second connection** while HA's is open? Does a new connection kick HA's? **Yes, and no (2026-11-08):** each Dyson took a subscriber and a publisher at once next to HA's connection. One subscription per device stayed open 5.5 minutes, and HA's own 30 s environment polls kept arriving the whole time (11 per device). None of HA's Dyson entities went `unavailable` in 22 samples, and `climate.evelyn` updated in HA at the end. The device answers every subscriber, so Lar also sees HA's polls, and HA sees Lar's. §14's single-connection fallback isn't needed.
3. Real `CURRENT-STATE`, `STATE-CHANGE` and environment payloads from Jim's devices, saved as test fixtures. **Saved 2026-11-08** in `plugins/dyson/tests/fixtures/` (serials replaced): a `CURRENT-STATE` and an environment message for each device. No `STATE-CHANGE` was captured, because nothing was toggled. The real payloads carry extra fields Lar ignores (`fnst`, `dial`, `rssi`, `scheduler`), and their `time` has milliseconds (`.000Z`). Office's `tact` and `hact` are `OFF`, because its continuous monitoring is off. DM's fixture test passes on them.
4. Do HA's `dyson_local` entries have hosts? **Yes (2026-11-08):** Evelyn `F3H-US-NHA4314A` at 192.168.68.56 and Office `F3H-US-NEA2442A` at 192.168.68.57, both type `455`, both answering on TCP 1883. HA also has a MyDyson cloud-account entry, which the import skips. The entries were copied through the File editor add-on (inside the add-on the config is at `/homeassistant`, and `ignore_pattern` doesn't block reading `.storage`) to `~/Library/Application Support/Lar/ha-config-entries.json` (0600, local entries only).
5. HA's Wakeup and Bedtime YAML (§2.1). **Done 2026-11-08:** recorded in §2.1; ids are `climate.evelyn` and `climate.office`.

---

## 3. How the work is split

### 3.1 Waves

```
Wave 0   F0   contracts + skeletons: lar-mqtt, dyson plugin, mock-dyson, CLI layout   (one agent)
         L0   live findings with Jim: HA's YAML, HA's Dyson entries, MQTT probe        (orchestrator, in parallel)
         │
Wave 1   batch A: MQ1 MQTT codec · DM Dyson model (protocol + entities) · U web UI entity page
(6)      batch B: IM import logic · CS `lar states` · G Wakeup golden test (after L0.1)
         │
Wave 2   MQ2 MQTT client · MD mock Dyson · IC `lar import dyson`
(3)      (MQ2 and MD start as soon as MQ1 merges)
         │
Wave 3   DC Dyson plugin: connections, actions, health
         │
Wave 4   E  end to end through the real binary, CI, footprint
         │
Wave 5   going live with Jim: import, smoke test, cutover, a week of mornings
```

Critical path: F0 → MQ1 → MQ2 → DC → E → live.

### 3.2 Why this split works

As in Phase 1 (its §3.2): contracts are frozen first, every file has exactly one owner, every boundary has a fake, and every judgment call is decided in the card.

- **The fakes:** `FakeBackend` (plugin API), `FakeHub` (UI), a fake dispatcher (G's simulated house), an in-test scripted broker (MQ2), and `mock-dyson`, a fake 455 on a loopback port (MD).
- **`mock-dyson` is written independently of the plugin's protocol code.** It shares only `lar-mqtt`'s packet codec. A misreading of the Dyson protocol in `DM` then shows up as a failing test instead of being mirrored by the mock. MQ1's golden byte vectors and L0's real device check the codec itself.
- **The pure parts are split from the I/O.** DM (messages and entities) and IM (import) have no sockets, so they run in wave 1 against the frozen types.

### 3.3 Orchestrator checklist

Same as Phase 1 §3.3, with these changes:
- Each chunk is an `Agent` call with `model: sonnet` and `isolation: worktree`. Its prompt is **§4 + §5 + its card**. Agents may read the main plan, this plan's §1–§2, the Phase 1 plan, and `~/github/libdyson` for background.
- **At most 3 agents at once** (the HAOS VM still holds about 6 GB of the Mac's 8 GB).
- **Each agent gets its own target directory:** `CARGO_TARGET_DIR=/Users/jimhe/.cache/lar-target-<card>`. After merging a card, delete its directory (each one is 3–5 GB, and on 2026-11-08 they filled the disk). Run `df -h ~` before each batch and keep 15 GB free.
- Review every diff against its card before merging. Send fixes back to the **same** agent with `SendMessage`.
- After each merge batch, run §4 rule 8 for the whole workspace (`--workspace` in place of `-p`) with the orchestrator's own target directory, plus `cargo deny check`.
- A chunk that needs a contract change stops and reports. The orchestrator decides, edits the contract on `main`, and tells affected agents to rebase.
- **L0 runs alongside F0.** If L0.1 changes the device names or the Wakeup action, patch §5.8 before launching G. If L0.3 finds that only MQTT 3.1.1 works, change `MqttVersion`'s default in `plugins/dyson/src/config.rs` on `main` before launching DC.

### 3.4 Cargo.lock

F0 adds only the three new workspace crates. No chunk adds an external crate. If a merge conflicts on `Cargo.lock`, take `main`'s and run `cargo check --workspace`.

---

## 4. Rules for every chunk (paste into every brief)

1. **Read first:** main plan §1, §3 and §5; this plan's §1, §2, §5 and your card. Before using a crate, read its docs.rs page for the pinned version (axum 0.8, minijinja 3, schemars 1, serde-saphyr 2, jiff 0.2, tokio 1.54 and ring 0.17 may be newer than you remember). For the Dyson protocol, `~/github/libdyson` is the reference; read it, don't copy it.
2. **Stay in your files.** Edit only the files your card says you own. If you need a change anywhere else, especially to a §5 contract, don't make it. Finish what you can, and put a "contract change request" with the exact diff in your report.
3. **No new dependencies** beyond `[workspace.dependencies]`.
4. **Lar runs on tokio's single-threaded (`current_thread`) runtime. Never block it:**
   - no file or database I/O on it
   - no `std::thread::sleep`
   - no CPU-heavy work
   - never hold a `std::sync` lock across `.await`

   Every long-running loop also waits on cancellation and exits within 1 s of it.
5. **Errors:** no `unwrap()`/`expect()` outside tests, unless a comment says why it can't fail. No `unsafe`. Library crates return `thiserror` types; `anyhow` only in the binary, xtask and plugin internals.
6. **Secrets never leak.** No Dyson credential, Wi-Fi password, MQTT password, token or ntfy topic appears in logs, errors, traces, `Debug` output or test snapshots. Wrap them in a type with a redacting `Debug`, and write a test that proves it.
7. **Tests are deterministic.**
   - No real network and no real Dyson. A test that needs one is `#[ignore]`, named `*_live`, and reads its settings from an environment variable.
   - Timing logic uses `#[tokio::test(start_paused = true)]` with `FakeClock` where no socket is involved.
   - Socket tests use real time with short timeouts, under 3 s of real waiting each unless your card says otherwise.
   - Never depend on the machine's time zone.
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

Signatures are binding. F0 makes them compile, using `todo!()` where another card owns the body. Pseudocode in `/* … */` shows intent, not exact fields.

### 5.1 Workspace changes

| Change | Notes |
|---|---|
| New crates | `crates/lar-mqtt` (`lar-mqtt`; the `crates/*` glob already includes it), `plugins/dyson` (`lar-plugin-dyson`), `tools/mock-dyson` (`mock-dyson`, lib + bin). Add the last two to `members`, and all three to `[workspace.dependencies]` as path dependencies. |
| `lar-mqtt` dependencies | `tokio` (already has `net`, `io-util`, `time`, `sync`, `macros`, `rt`), `ring`, `thiserror`, `tracing`. Dev: `tokio` with `test-util`. |
| `lar-plugin-dyson` dependencies | `lar-plugin-api`, `lar-mqtt`, `anyhow`, `async-trait`, `futures-util`, `jiff`, `ring`, `schemars`, `serde`, `serde_json`, `tokio`, `tracing`. Dev: `lar-plugin-api` (`testing`), `mock-dyson`, `tokio` (`test-util`, `rt-multi-thread`). |
| `mock-dyson` dependencies | `lar-mqtt`, `serde_json`, `tokio`, `tracing`, `anyhow`. |
| `lar` | feature `dyson = ["dep:lar-plugin-dyson"]`, added to `default`; `lar-plugin-dyson` (optional) and `lar-config` as dependencies (`lar-config` is already one); `mock-dyson` as a dev-dependency. |
| No external crates | `cargo deny check` must stay clean without changes to `deny.toml`. |

### 5.2 File ownership

```
Cargo.toml                                                                     [F0]
crates/lar-mqtt/**          Cargo.toml src/lib.rs (in full) src/packet.rs (types)   [F0]
                            src/packet.rs (bodies)  tests/packet.rs                 [MQ1]
                            src/client.rs  tests/client.rs                          [MQ2]
plugins/dyson/              Cargo.toml src/config.rs (in full) tests/schema.rs      [F0]
                            src/lib.rs (skeleton, Timings, ENTITY_ACTIONS)          [F0]
                            src/protocol.rs src/entities.rs (types and signatures)  [F0]
                            src/protocol.rs src/entities.rs (bodies) src/model_tests.rs  [DM]
                            src/import.rs (signatures)                              [F0]
                            src/import.rs (bodies) src/import_tests.rs              [IM]
                            src/lib.rs (bodies) src/link.rs tests/plugin.rs         [DC]
                            tests/fixtures/*.json                                   [L0, committed by the orchestrator]
tools/mock-dyson/           Cargo.toml src/main.rs (in full) src/lib.rs (signatures)  [F0]
                            src/lib.rs (bodies) src/sim.rs tests/mock.rs            [MD]
crates/lar/                 Cargo.toml src/main.rs src/plugins.rs                   [F0]
                            src/cli.rs (only the `states` stub)                     [F0]
                            src/cli.rs (`states` body) tests/states.rs              [CS]
                            src/import.rs tests/import.rs                           [F0 stub, then IC]
                            tests/dyson_e2e.rs tests/live_config_e2e.rs             [E]
crates/lar-api/             src/ui/mod.rs src/ui/controls.rs                        [U]
                            templates/entity.html templates/status.html tests/ui_entities.rs  [U]
crates/lar-automation/tests/wakeup.rs                                          [G]
dev/live-config/automations/wakeup.yaml                                        [G]
dev/live-config/plugins/dyson.yaml  dev/live-config/secrets.yaml.example       [E]
dev/ci-config/**  .github/workflows/ci.yml  budgets.toml  bench/BASELINE.md    [E]
phase-2-plan.md §2.1 §2.4 (findings)                                           [L0, the orchestrator]
```

### 5.3 `lar-mqtt` (F0: `lib.rs` in full and the `packet.rs` types; MQ1: codec; MQ2: client)

```rust
// ---- lib.rs (F0 writes it in full) ----
pub mod packet;                       // MQ1
mod client;                           // MQ2
pub use client::{connect, Client, Events};

/// MQTT 3.1 ("MQIsdp", level 3) or 3.1.1 ("MQTT", level 4).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Protocol { #[default] V31, V311 }
impl Protocol { pub fn name(self) -> &'static str; pub fn level(self) -> u8; }

/// QoS 2 is not supported anywhere in Lar.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum QoS { AtMostOnce, AtLeastOnce }

/// An MQTT password. `Debug` prints `Password(<redacted>)`.
#[derive(Clone, PartialEq, Eq)]
pub struct Password(String);
impl Password { pub fn new(s: impl Into<String>) -> Self; pub fn expose(&self) -> &str; }

#[derive(Clone, Debug)]
pub struct ConnectOptions {
    pub host: String,
    pub port: u16,
    pub client_id: String,
    pub username: Option<String>,
    pub password: Option<Password>,
    pub protocol: Protocol,
    pub keep_alive: Duration,       // default 60 s: a PINGREQ goes out after this long without sending
    pub connect_timeout: Duration,  // default 10 s: TCP connect plus CONNACK
    pub ack_timeout: Duration,      // default 5 s: PUBACK, SUBACK, UNSUBACK, PINGRESP, and each socket write
    pub max_packet: usize,          // default 256 KiB: a bigger incoming packet kills the connection
}
impl ConnectOptions { pub fn new(host: impl Into<String>, port: u16, client_id: impl Into<String>) -> Self; }

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Message { pub topic: String, pub payload: Vec<u8>, pub qos: QoS, pub retain: bool }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConnectReturnCode {
    Accepted, UnacceptableProtocol, IdentifierRejected, ServerUnavailable, BadCredentials, NotAuthorized, Other(u8),
}
impl ConnectReturnCode { pub fn from_byte(b: u8) -> Self; pub fn to_byte(self) -> u8; }   // 0..=5, then Other

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum MqttError {
    #[error("connection failed: {0}")] Io(String),
    #[error("timed out waiting for {0}")] Timeout(&'static str),       // "CONNACK", "PUBACK", "SUBACK", "UNSUBACK", "PINGRESP", "write"
    #[error("the broker refused the connection: {0:?}")] Refused(ConnectReturnCode),
    #[error("protocol error: {0}")] Protocol(String),
    #[error("connection closed")] Closed,
}

/// `prefix` (cut to 15 characters) plus random lowercase hex from `ring::rand::SystemRandom`,
/// 23 characters in all, which is MQTT 3.1's limit.
pub fn random_client_id(prefix: &str) -> String;

// ---- packet.rs (F0: these types in full, including Connect's Debug; MQ1: the bodies) ----
#[derive(Clone, PartialEq, Eq)]   // Debug written by hand: the password prints as <redacted>
pub struct Connect {
    pub protocol: Protocol, pub client_id: String, pub clean_session: bool, pub keep_alive_secs: u16,
    pub username: Option<String>, pub password: Option<Vec<u8>>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Publish { pub dup: bool, pub qos: QoS, pub retain: bool, pub topic: String,
                     pub pkid: Option<u16>,   // Some exactly when qos is AtLeastOnce
                     pub payload: Vec<u8> }
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Packet {
    Connect(Connect),
    ConnAck { session_present: bool, code: ConnectReturnCode },
    Publish(Publish),
    PubAck { pkid: u16 },
    Subscribe { pkid: u16, topics: Vec<(String, QoS)> },
    SubAck { pkid: u16, granted: Vec<Option<QoS>> },   // None is 0x80, refused
    Unsubscribe { pkid: u16, topics: Vec<String> },
    UnsubAck { pkid: u16 },
    PingReq, PingResp, Disconnect,
}
impl Packet { pub fn encode(&self, out: &mut Vec<u8>) -> Result<(), MqttError>; }
/// Incremental: keeps partial packets between calls.
pub struct Decoder { /* buffer, max_packet */ }
impl Decoder { pub fn new(max_packet: usize) -> Self; pub fn feed(&mut self, bytes: &[u8]) -> Result<Vec<Packet>, MqttError>; }
/// MQTT topic filter matching with `+` (one level) and `#` (the rest, last level only).
pub fn topic_matches(filter: &str, topic: &str) -> bool;

// ---- client.rs (MQ2) ----
/// Connects, sends CONNECT (clean session), waits for CONNACK, then spawns the connection's driver task.
pub async fn connect(opts: ConnectOptions) -> Result<(Client, Events), MqttError>;
/// Cheap to clone. Every method fails with `Closed` once the connection is gone.
#[derive(Clone)] pub struct Client { /* mpsc::Sender<Command>, Arc<AtomicBool> closed */ }
impl Client {
    pub async fn subscribe(&self, topic: &str, qos: QoS) -> Result<Option<QoS>, MqttError>;   // waits for SUBACK
    pub async fn publish(&self, topic: &str, payload: Vec<u8>, qos: QoS, retain: bool) -> Result<(), MqttError>;  // QoS 1 waits for PUBACK
    pub async fn disconnect(&self);   // sends DISCONNECT and closes; never fails
    pub fn is_closed(&self) -> bool;
}
/// Incoming messages. Yields the error that ended the connection once, then `Closed` forever.
pub struct Events { /* mpsc::Receiver<Result<Message, MqttError>> */ }
impl Events { pub async fn recv(&mut self) -> Result<Message, MqttError>; }
```

### 5.4 The `dyson` plugin

**`config.rs` (F0 writes it in full, `validate` and its tests included).** Every struct uses `deny_unknown_fields` and derives `JsonSchema`; doc comments become help text.

```rust
pub struct DysonConfig {
    /// The Dysons Lar controls.
    pub devices: Vec<DeviceConfig>,
    /// The unit for temperatures in entity states and in `climate.set_temperature`.
    #[serde(default)] pub temperature_unit: TemperatureUnit,
    /// How often to ask each Dyson for its sensor readings, in seconds (at least 10).
    #[serde(default = "thirty")] /* advanced */ pub environment_interval_secs: u64,
    /// The MQTT version the Dysons speak. Home Assistant's Dyson integration uses 3.1.
    #[serde(default)] /* advanced */ pub mqtt_version: MqttVersion,
}
pub struct DeviceConfig {
    /// What Lar calls it. Entity ids come from it: "Office" gives `climate.office`.
    pub name: String,
    /// The serial number, as on the sticker: AB1-US-ABC1234A.
    pub serial: String,
    /// The device's local MQTT password (Home Assistant's `credential`).
    /* writeOnly */ pub credential: String,
    /// The product type. Only "455" (Pure Hot+Cool Link) is supported.
    #[serde(default = "type_455")] pub product_type: String,
    /// The Dyson's IP address or host name. Reserve a fixed address for it in the router.
    pub host: String,
    /// The device's MQTT port.
    #[serde(default = "port_1883")] /* advanced */ pub port: u16,
}
#[serde(rename_all = "lowercase")] pub enum TemperatureUnit { #[default] Celsius, Fahrenheit }
impl TemperatureUnit { pub fn symbol(self) -> &'static str; }               // "°C" | "°F"
pub enum MqttVersion { #[default] #[serde(rename = "3.1")] V31, #[serde(rename = "3.1.1")] V311 }
impl MqttVersion { pub fn protocol(self) -> lar_mqtt::Protocol; }
/// Normalizes in place ("455A" becomes "455"; name, serial and host are trimmed), then checks the rules below.
pub fn validate(cfg: &mut DysonConfig) -> Result<(), PluginError>;
```

`DeviceConfig`'s `Debug` prints the credential as `<redacted>`. The rules for `validate`, with their exact messages (`i` is the index, `N` the trimmed name):

| Rule | Message (`PluginError::Config`) |
|---|---|
| at least one device | `devices must list at least one Dyson` |
| name not empty | `devices[i]: name must not be empty` |
| `slugify(name)` unique | `devices[i] (N): another device has the same entity prefix `<slug>`` |
| serial matches `^[0-9A-Z]{3}-[A-Z]{2}-[0-9A-Z]{8}$` (checked by hand; there's no regex crate) | `devices[i] (N): serial "<serial>" doesn't look like a Dyson serial (AB1-US-ABC1234A)` |
| serials unique | `devices[i] (N): serial <serial> is listed twice` |
| product type `455` after normalizing | `devices[i] (N): product type <t> is not supported yet; Lar supports the Pure Hot+Cool Link (455)` |
| credential not empty | `devices[i] (N): credential must not be empty` |
| host not empty, no `://`, no whitespace | `devices[i] (N): host must be the Dyson's IP address or host name (reserve one for it in the router)` |
| port not 0 | `devices[i] (N): port must not be 0` |
| `environment_interval_secs` ≥ 10 | `environment_interval_secs must be at least 10` |

**`lib.rs` (F0: skeleton; DC: bodies).** `pub struct Dyson`, `Default`; `domain()` is `"dyson"` and `config_schema()` is `schemars::schema_for!(DysonConfig)`, both real. `setup`, `run` and `call` are `todo!()`. F0 also writes:

```rust
/// The entity actions the plugin declares in setup, besides the service action `dyson.refresh`.
pub const ENTITY_ACTIONS: &[(&str, &str)] = &[
    ("fan", "turn_on"), ("fan", "turn_off"), ("fan", "set_percentage"), ("fan", "oscillate"), ("fan", "set_preset_mode"),
    ("climate", "turn_on"), ("climate", "turn_off"), ("climate", "set_hvac_mode"), ("climate", "set_temperature"),
    ("switch", "turn_on"), ("switch", "turn_off"),
];
/// Timings that tests shorten; `Default` gives the production values (D16, D20).
#[derive(Clone, Copy, Debug)]
pub struct Timings {
    pub backoff_base: Duration,        // 1 s
    pub backoff_max: Duration,         // 60 s
    pub first_state: Duration,         // 10 s: from SUBACK to the first CURRENT-STATE
    pub connect_wait: Duration,        // 10 s: connect on demand
    pub refresh_wait: Duration,        // 5 s
    pub outage_grace: Duration,        // 120 s: Degraded, then Down
    pub environment_interval: Option<Duration>,   // None: the config's value
    pub silence: Option<Duration>,                // None: max(3 × environment interval, 90 s)
}
impl Dyson { #[doc(hidden)] pub fn with_test_timings(t: Timings) -> Self; }
mod config; pub mod protocol; pub mod entities; pub mod import; mod link;
#[cfg(test)] mod model_tests; #[cfg(test)] mod import_tests;   // empty files from F0
pub use config::{DysonConfig, DeviceConfig, TemperatureUnit, MqttVersion, validate};
```

**`protocol.rs` (F0: signatures; DM: bodies).**

```rust
/// The raw Dyson codes last reported. STATE-CHANGE's [old, new] pairs keep the new value.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DeviceState {
    pub product: BTreeMap<String, String>,       // from product-state
    pub env: BTreeMap<String, String>,           // from ENVIRONMENTAL-CURRENT-SENSOR-DATA's data
    pub state_seen: Option<jiff::Timestamp>,     // last CURRENT-STATE or STATE-CHANGE
    pub env_seen: Option<jiff::Timestamp>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)] pub enum Applied { State, Environment, Ignored }
impl DeviceState {
    /// Merges one message from the status topic. Unknown `msg` values are `Ignored`; bad JSON is an Err.
    pub fn apply(&mut self, payload: &[u8], now: jiff::Timestamp) -> Result<Applied, String>;
    pub fn product(&self, key: &str) -> Option<&str>;
    pub fn env(&self, key: &str) -> Option<&str>;
}
pub fn status_topic(product_type: &str, serial: &str) -> String;    // "455/<serial>/status/current"
pub fn command_topic(product_type: &str, serial: &str) -> String;   // "455/<serial>/command"
pub fn mqtt_time(now: jiff::Timestamp) -> String;                   // "2026-11-08T14:45:00Z"
pub fn request_current_state(now: jiff::Timestamp) -> Vec<u8>;
pub fn request_environment(now: jiff::Timestamp) -> Vec<u8>;
/// {"msg":"STATE-SET","time":…,"mode-reason":"LAPP","data":{…fields}}
pub fn state_set(now: jiff::Timestamp, fields: &[(&'static str, String)]) -> Vec<u8>;
```

**`entities.rs` (F0: signatures; DM: bodies).** `p` is `slugify(name)`.

```rust
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role { Fan, Climate, NightMode, Temperature, Humidity, AirQuality, Voc, Tilt, Connected }
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ids { pub fan: EntityId, pub climate: EntityId, pub night_mode: EntityId, pub temperature: EntityId,
                 pub humidity: EntityId, pub air_quality: EntityId, pub voc: EntityId, pub tilt: EntityId,
                 pub connected: EntityId }
impl Ids {
    pub fn new(prefix: &str) -> Result<Self, InvalidEntityId>;
    pub fn descs(&self, name: &str) -> Vec<EntityDesc>;   // friendly names: "Office", "Office Night Mode", "Office Temperature", …
    pub fn role(&self, id: &EntityId) -> Option<Role>;
}
/// Every entity's state and attributes for one device.
pub fn render(ids: &Ids, name: &str, state: &DeviceState, connected: bool, last_error: Option<&str>,
              unit: TemperatureUnit) -> Vec<(EntityId, String, Attributes)>;
/// The STATE-SET fields for `action` ("climate.set_hvac_mode") on an entity with `role`. Err is the message for BadData.
pub fn command(role: Role, action: &str, data: &serde_json::Value, state: &DeviceState,
               unit: TemperatureUnit) -> Result<Vec<(&'static str, String)>, String>;
```

The entities (DM implements; ids follow HA's `dyson_local`):

| Entity | State | Attributes (besides `friendly_name`) |
|---|---|---|
| `fan.<p>` | `on` for `fmod` FAN or AUTO; `off` for OFF | `percentage`: `fnsp` × 10 when on with a numeric speed, `null` when `fnsp` is AUTO, `0` when off. `percentage_step: 10`, `oscillating` (`oson` ON), `preset_mode` (`"auto"` when `fmod` AUTO, else `null`), `preset_modes: ["auto"]` |
| `climate.<p>` | `off` when `fmod` OFF; `heat` when `hmod` HEAT; else `cool` | `hvac_modes: ["off","heat","cool"]`; `hvac_action`: `off` when off, `heating` when `hsta` HEAT, `idle` when `hmod` HEAT without heating, else `cooling`; `current_temperature` (from `tact`); `temperature` (the target, from `hmax`); `min_temp`/`max_temp` (1/37 °C, or 34/98 °F); `target_temp_step: 1`; `temperature_unit` (`°C` or `°F`) |
| `switch.<p>_night_mode` | `on`/`off` from `nmod` | |
| `sensor.<p>_temperature` | from `tact` | `unit_of_measurement` (`°C`/`°F`), `device_class: temperature`, `state_class: measurement` |
| `sensor.<p>_humidity` | from `hact`, an integer | `unit_of_measurement: "%"`, `device_class: humidity`, `state_class: measurement` |
| `sensor.<p>_air_quality_index` | from `pact`, an integer | `device_class: aqi`, `state_class: measurement` |
| `sensor.<p>_volatile_organic_compounds_index` | from `vact`, an integer | `device_class: aqi`, `state_class: measurement` |
| `binary_sensor.<p>_tilt` | `on` for TILT, `off` for OK | |
| `binary_sensor.<p>_connected` | `on`/`off` | `device_class: connectivity`; `host`; `last_error` (when off and known) |

Rendering rules:
- **Temperatures:** room temperature °C = `tact / 10 − 273.15`; target °C = `hmax / 10 − 273` (D17). °F = °C × 9/5 + 32. Room temperatures are rounded to 0.1 and targets to whole degrees, in the configured unit, rounding half away from zero (`f64::round`). To avoid binary floating-point surprises, compute room temperatures in tenths straight from the raw value and round once: °C × 10 = `tact − 2731.5`, °F × 10 = that × 9/5 + 320. States always have one decimal for room temperatures (`20.0`, `67.7`) and none for targets (`72`).
- **Environment values** `OFF`, `INIT` and `FAIL` give state `unknown` plus the attribute `dyson_value` with the raw code. A field never reported is `unknown`.
- **Disconnected:** every entity except `_connected` is `unavailable`, with only `friendly_name`.
- **Connected but no `CURRENT-STATE` yet:** product entities are `unknown`.

The commands, as `STATE-SET` fields in this order (DM implements; D17):

| Action | Fields |
|---|---|
| `fan.turn_on` | `preset_mode: auto` → `fmod AUTO`. `percentage: p` → as `fan.set_percentage`. Neither → `fmod AUTO` if it is AUTO now, else `fmod FAN`. |
| `fan.turn_off`, `climate.turn_off` | `fmod OFF` |
| `climate.turn_on` | `fmod AUTO` if it is AUTO now, else `fmod FAN` |
| `fan.set_percentage` | `percentage` from 0 to 100, else an error. 0 → `fmod OFF`. Otherwise `fmod FAN`, `fnsp` = `ceil(p / 10)` as `%04d`. |
| `fan.oscillate` | `oscillating` (a boolean) → `oson ON` or `OFF` |
| `fan.set_preset_mode` | `auto` → `fmod AUTO`; anything else is an error listing `["auto"]` |
| `climate.set_hvac_mode` | `off` → `fmod OFF`. `heat` → `fmod FAN` (only if `fmod` is OFF or unknown), then `hmod HEAT`. `cool` → the same, with `hmod OFF`. Anything else is an error listing the three modes. |
| `climate.set_temperature` | `temperature` (a number, required) in the configured unit. Target kelvin × 10 = `round((°C + 273) × 10)`; it must be 2740–3100, else an error naming the range in the configured unit. Fields: `hmod HEAT`, `hmax` as `%04d`. With an optional `hvac_mode`, the fields are that mode's fields followed by `hmax`, and `hmod HEAT` is only added when the mode is `heat`. |
| `switch.turn_on`, `switch.turn_off` on the night-mode switch | `nmod ON` or `OFF` |
| anything else | `<entity> does not support <action>` |

Commands are always sent, even when the cached state says they're already done, so a stale cache never skips one.

### 5.5 `mock-dyson` (F0: `main.rs` in full and `lib.rs` signatures; MD: bodies)

A fake 455: an MQTT 3.1/3.1.1 broker on one loopback port that behaves like the device. It shares `lar_mqtt::packet` for framing and nothing else with the plugin.

```rust
#[derive(Clone, Debug)] pub struct DeviceSpec { pub serial: String, pub credential: String, pub product_type: String }
pub struct MockDyson { pub addr: SocketAddr, pub handle: Handle, /* task, cancel */ }
pub async fn start(listen: SocketAddr, spec: DeviceSpec) -> std::io::Result<MockDyson>;
impl MockDyson { pub async fn stop(self); }        // closes every client and frees the port
#[derive(Clone)] pub struct Handle(/* Arc<Mutex<Sim>> */);
impl Handle {
    pub fn product(&self) -> BTreeMap<String, String>;
    pub fn set_product(&self, key: &str, value: &str);   // also sends STATE-CHANGE to subscribers
    pub fn set_env(&self, key: &str, value: &str);       // seen on the next environment request
    pub fn commands(&self) -> Vec<serde_json::Value>;    // every JSON message received on the command topic, in order
    pub fn connections(&self) -> usize;
    pub fn ignore_state_set(&self, on: bool);            // accept STATE-SET (PUBACK) but change nothing
    pub fn go_silent(&self, on: bool);                   // answer nothing at all, PINGREQ included
    pub fn drop_clients(&self);                          // close every client socket now
    pub fn set_protocols(&self, levels: &[u8]);          // default [3, 4]
    pub fn set_max_clients(&self, max: Option<usize>, kick_oldest: bool);   // default None
    pub fn set_apply_delay(&self, d: Duration);          // default 200 ms
}
```

`main.rs`: `mock-dyson --device <listen>=<serial>:<credential> [--device …] [--apply-delay-ms <n>]`. It prints `LISTENING <serial> <addr>` for each device, then runs until killed.

The initial state, and how the simulation behaves:

| | |
|---|---|
| `product` | `fmod FAN`, `fnsp 0004`, `oson OFF`, `nmod OFF`, `hmod HEAT`, `hsta HEAT`, `hmax 2950`, `tilt OK`, `ffoc OFF`, `rhtm ON`, `qtar 0003`, `filf 3500`, `ercd NONE`, `wacd NONE` |
| `env` | `tact 2930`, `hact 0045`, `pact 0002`, `vact 0001`, `sltm OFF` |
| `hsta` | recomputed after every change: `HEAT` when `fmod` isn't OFF, `hmod` is HEAT and `tact` < `hmax`; else `OFF` |
| CONNECT | username must be the serial and password the credential, else CONNACK 4. A protocol level not in `set_protocols` gets CONNACK 1. At level 3, a client id over 23 characters gets CONNACK 2. Over `max_clients`: CONNACK 3, or with `kick_oldest` the oldest client's socket is closed and the new one accepted. |
| SUBSCRIBE | `<type>/<serial>/status/current` is granted QoS 0; any other filter gets 0x80. |
| `REQUEST-CURRENT-STATE` | answers `CURRENT-STATE` with every `product` field as a plain string, plus `"time"`, `"mode-reason":"LAPP"`, `"state-reason":"MODE"` |
| `REQUEST-PRODUCT-ENVIRONMENT-CURRENT-SENSOR-DATA` | answers `ENVIRONMENTAL-CURRENT-SENSOR-DATA` with `env` under `data` |
| `STATE-SET` | PUBACK at once; after `apply_delay`, applies `data`, recomputes `hsta`, and sends `STATE-CHANGE` with **every** product field as `[old, new]` |
| PINGREQ | PINGRESP |

### 5.6 Command line additions (F0: the clap definitions in full)

```
lar states [<prefix>] [--attributes]                                                    (CS)
lar import dyson --from <file|-> [--host <serial>=<host>]... [--temperature-unit celsius|fahrenheit] [--force]   (IC)
lar import dyson --wifi-ssid <ssid> --name <name> --host <host> [--temperature-unit …]  (IC; reads the Wi-Fi password from stdin)
```

Both take `--config` or `LAR_CONFIG` through the existing `ClientArgs`. `lar states` needs a running Lar; `lar import` doesn't. F0 adds `Command::States { prefix, attributes, client }` and `Command::Import { what: ImportCommand }` with `ImportCommand::Dyson(DysonImportArgs)`. Exactly one of `--from` and `--wifi-ssid` is required, and `--wifi-ssid` requires `--name` and one `--host`. Dispatch goes to `cli::states(&client, prefix.as_deref(), attributes)` and `import::dyson(&args)`; F0 writes both as `todo!()` stubs.

`import.rs` in the plugin (F0: signatures; IM: bodies):

```rust
#[derive(Clone, PartialEq, Eq)]   // Debug by hand: the credential prints as <redacted>
pub struct ImportedDevice { pub name: String, pub serial: String, pub credential: String,
                            pub product_type: String, pub host: Option<String> }
pub const HEADER: &str = "# Imported by `lar import dyson`";
/// The dyson_local devices in HA's .storage/core.config_entries, plus notes about entries skipped.
pub fn from_ha_config_entries(json: &str) -> Result<(Vec<ImportedDevice>, Vec<String>), String>;
/// A device from its Wi-Fi sticker: SSID `DYSON-<serial>-<type>`, credential = base64(SHA-512(password)).
pub fn from_wifi(ssid: &str, password: &str, name: &str, host: &str) -> Result<ImportedDevice, String>;
/// The devices of an already-imported, already-parsed file, for merging.
pub fn from_config(cfg: &DysonConfig) -> Vec<ImportedDevice>;
/// Replaces devices with the same serial; keeps the existing order, then appends the new ones.
pub fn merge(existing: Vec<ImportedDevice>, new: Vec<ImportedDevice>) -> Vec<ImportedDevice>;
pub fn secret_name(name: &str) -> String;   // "dyson_<slugify(name)>_credential"
/// The plugin file's text and the secrets to store.
pub fn render(devices: &[ImportedDevice], unit: TemperatureUnit, source: &str, today: jiff::civil::Date)
    -> (String, Vec<(String, String)>);
```

### 5.7 The web UI's entity page (U)

- **Status page:** each entity id links to `/ui/entities/<entity_id>`.
- **`GET /ui/entities/{entity_id}`:** the state, last changed and last updated, an attributes table (values as compact JSON), the owning plugin (a link to its page), and a **Controls** section. `404` for an unknown entity.
- **Controls:** one small form for each action the owning plugin registered whose domain is the entity's domain (the owner is the `PluginInfo` whose `entities` contains the id). Each form posts to `POST /ui/entities/{entity_id}/call` with `csrf`, `action` (for example `climate.set_hvac_mode`) and `v` (the value), or `data` for the fallback.

  | Action | Input | Data sent |
  |---|---|---|
  | `<domain>.turn_on`, `<domain>.turn_off`, `<domain>.toggle`, `button.press` | a button | `{}` |
  | `climate.set_hvac_mode` | a select from the `hvac_modes` attribute | `{"hvac_mode": v}` |
  | `climate.set_temperature` | a number from `min_temp` to `max_temp` with step `target_temp_step` (default 1), prefilled from `temperature` | `{"temperature": v}` as a number |
  | `fan.set_percentage` | a number from 0 to 100 with step `percentage_step` (default 1), prefilled from `percentage` | `{"percentage": v}` as an integer |
  | `fan.oscillate` | a select, on or off | `{"oscillating": true or false}` |
  | `fan.set_preset_mode` | a select from `preset_modes` | `{"preset_mode": v}` |
  | `select.select_option` | a select from `options` | `{"option": v}` |
  | any other action | a textarea "data (a JSON object)"; empty means `{}` | the parsed object |

- **The POST:** check CSRF; check `action` is one the page would show; check a select value is among its options and a number parses and is in range (otherwise `400` with the page and the error). Then `hub.call(ActionCall { domain, name, target: [entity_id], data })`. Success redirects with 303 to `/ui/entities/<id>?done=<action>`, which shows "Done: <action>". A `HubError` re-renders the page with the error, using the status code mapping `hub_error_page` already uses.
- No JavaScript, as in D6. The page is only rendered when opened.

### 5.8 The Lar version of Wakeup (G writes it; G and E test it)

`dev/live-config/automations/wakeup.yaml`. **Ids confirmed by L0.1 on 2026-11-08** (§2.1). HA's version uses `fan.turn_off`; `climate.set_hvac_mode: off` sends the same `fmod OFF`.

```yaml
id: wakeup
alias: Wakeup
description: Turn both Dyson heaters off in the morning. Ported from HA's "Wakeup" (phase-2-plan.md section 5.8).
triggers:
  - trigger: time
    at: "06:45:00"
actions:
  # Fresh state first. A failure only leaves the confirm step below less to go on.
  - action: dyson.refresh
    continue_on_error: true
  - repeat:
      sequence:
        - action: climate.set_hvac_mode
          target:
            entity_id:
              - climate.evelyn
              - climate.office
          data:
            hvac_mode: "off"
          continue_on_error: true
        # D18: "off" or "cool" confirms it; "unavailable" doesn't.
        - wait_template: >-
            {{ states('climate.evelyn') in ['off', 'cool']
               and states('climate.office') in ['off', 'cool'] }}
          timeout: "00:00:30"
      until: >-
        {{ (states('climate.evelyn') in ['off', 'cool']
            and states('climate.office') in ['off', 'cool'])
           or repeat.index >= 3 }}
  - if:
      - condition: template
        value_template: >-
          {{ not (states('climate.evelyn') in ['off', 'cool']
                  and states('climate.office') in ['off', 'cool']) }}
    then:
      - action: notify.ntfy
        continue_on_error: true
        data:
          title: "🔥 Heater still on"
          message: >-
            Wakeup couldn't turn the heaters off. Evelyn: {{ states('climate.evelyn') }},
            office: {{ states('climate.office') }}.
          priority: 4
          tags: [warning]
mode: single
```

Worst case, the run takes about 2¼ minutes: one refresh, then three attempts of at most 10 s (connect on demand) plus 30 s (the wait). That's main plan §4.2's "within 2 min", give or take one attempt.

Bedtime's heater steps are written in wave 5 (§11 step 6) as `bedtime_heaters.yaml`, from what L0.1 recorded in §2.1: `fan.turn_on` and night mode on for `evelyn` only, at 19:30.

---

## 6. Wave 0

### F0: Contracts and skeletons

- **Owns:** the [F0] files in §5.2.
- **Steps:**
  1. The workspace changes in §5.1.
  2. `lar-mqtt`: `lib.rs` in full (including `random_client_id`, `Password`'s `Debug` and `ConnectOptions::new`'s defaults); `packet.rs` with every type in full, `Connect`'s hand-written `Debug`, and `todo!()` bodies; `client.rs` with the §5.3 signatures and `todo!()` bodies.
  3. `plugins/dyson`: `config.rs` in full with `validate`; `lib.rs` as §5.4 describes; `protocol.rs`, `entities.rs` and `import.rs` with their signatures and `todo!()` bodies; empty `link.rs`, `model_tests.rs` and `import_tests.rs`.
  4. `tools/mock-dyson`: `main.rs` in full; `lib.rs` with the §5.5 signatures and `todo!()` bodies.
  5. `crates/lar`: the `dyson` feature, `plugins.rs` entries for `dyson`, the §5.6 clap definitions and dispatch, a `cli::states` stub, and `import.rs` with a `dyson` stub.
- **Tests:**
  - `validate`: one passing config, and one failing case per rule in §5.4's table, each checking the exact message. A credential value never appears in any message.
  - `DeviceConfig`'s `Debug` hides the credential; `Password`'s and `Connect`'s `Debug` hide the password.
  - `tests/schema.rs`: `credential` is `writeOnly` inside the `devices` items (resolve `$ref`), and `environment_interval_secs`, `mqtt_version` and `port` carry `x-lar-advanced`.
  - `random_client_id("lar-")`: 23 characters, starts with `lar-`, the rest lowercase hex, two calls differ; a 20-character prefix is cut to 15.
  - `Protocol::V31.name()` is `MQIsdp` with level 3; `V311` is `MQTT` with level 4. `ConnectReturnCode` round trips through bytes 0–5 and 9 (`Other(9)`).
  - `lar --help` lists `states` and `import`; `plugins.rs`'s test covers `dyson`.
- **Done when:** `cargo check --workspace --all-targets --all-features` passes, and `cargo test --workspace --all-features` passes (tests that reach a `todo!()` are `#[ignore = "until card <X>"]`, listed in the report).
- **Size:** about 600 lines, mostly declarations.

### L0: Live findings (the orchestrator, with Jim; runs alongside F0)

No Lar code. Nothing here turns a heater on or off.

1. **HA's automations.** In HA's UI (Jim's browser, or the browser pane if Jim is signed in there), open Wakeup and Bedtime in YAML mode and paste them into §2.1, with device steps rewritten as entity ids. Record the two Dysons' names and their `climate`, `fan` and temperature entity ids. If the heater action or the ids differ from §5.8, patch §5.8.
2. **HA's Dyson entries.** Jim copies `/config/.storage/core.config_entries` to the Mac: through the File editor add-on (if `.storage` doesn't show, remove it from the add-on's `ignore_pattern` option for a moment), the Samba add-on, or the Terminal & SSH add-on. Save it as `~/Library/Application Support/Lar/ha-config-entries.json` with mode 0600; it's deleted after wave 5's import. With `jq`, list each `dyson_local` entry's `name`, `serial`, `device_type` and `host`, without printing `credential`. If a host is empty, Jim finds the Dyson's IP in the Deco app and reserves it.
3. **MQTT probe** (with Jim's OK to `brew install mosquitto`; only its client tools are used). For each Dyson, with HA still connected, and with the password read from the JSON file with `jq` so it is never typed or echoed:
   1. `mosquitto_sub -V mqttv31 -h <host> -u <serial> -P <credential> -i lar-probe -t '455/<serial>/status/current' -v`, then from a second shell `mosquitto_pub -V mqttv31 … -t '455/<serial>/command' -m '{"msg":"REQUEST-CURRENT-STATE","time":"<now, UTC>"}'`, and the same with `REQUEST-PRODUCT-ENVIRONMENT-CURRENT-SENSOR-DATA`. Record whether it connects and answers.
   2. The same with `-V mqttv311`.
   3. Keep the subscription open for 5 minutes. Meanwhile, check in HA's UI that both Dysons' entities stay available and keep updating. Then answer §2.4's question 2: does the second connection work, and does it kick HA?
   4. If Jim changes something from the Dyson app or HA during those 5 minutes (night mode on, then off), a `STATE-CHANGE` gets captured too.
   5. Save one `CURRENT-STATE`, one environment message and any `STATE-CHANGE` to `plugins/dyson/tests/fixtures/`, with each serial replaced by `AB1-US-ABC1234A` and no credential. Commit them on `main` once F0 has merged.
4. **Record** the answers in §2.4. If only MQTT 3.1.1 works, change the default in `config.rs` (§3.3). If a second connection doesn't work or kicks HA, plan §14's single-connection fallback with Jim before wave 5.

---

## 7. Wave 1 (6 chunks; batch A: MQ1, DM, U; batch B: IM, CS, G)

### MQ1: The MQTT packet codec

- **Owns:** `crates/lar-mqtt/src/packet.rs` (bodies), `crates/lar-mqtt/tests/packet.rs`.
- **Build:** `encode`, `Decoder` and `topic_matches` for the packets in §5.3, per the MQTT 3.1 and 3.1.1 specifications.
  - **Remaining length** is the variable-length integer of 1–4 bytes. A fifth continuation byte is a `Protocol` error. Encoding more than 268,435,455 bytes is an error.
  - **Strings** are a big-endian u16 length plus UTF-8; invalid UTF-8 or a string over 65,535 bytes is an error.
  - **CONNECT:** protocol name and level from `Protocol`; flags username 0x80, password 0x40, clean session 0x02. The encoder never sets a will. The decoder reads and discards a will (flag 0x04), and rejects the reserved bit 0x01.
  - **CONNACK** is 2 bytes; in 3.1 the first is 0, and the decoder reads bit 0 as `session_present` either way.
  - **PUBLISH:** flags dup 0x08, QoS bits 0x06, retain 0x01. QoS 2 or 3 is a `Protocol` error. A packet id is present only for QoS 1.
  - **SUBSCRIBE and UNSUBSCRIBE** must carry flags 0x2 (the decoder checks); **SUBACK** return codes 0 and 1 are granted, 0x80 is refused, anything else is an error.
  - **PUBACK and UNSUBACK** are 2 bytes; **PINGREQ, PINGRESP and DISCONNECT** are empty. Packet types 5, 6 and 7 (QoS 2) and 15 are `Protocol` errors.
  - **`Decoder::feed`** appends bytes and returns every complete packet; a partial one waits for the next call. A packet longer than `max_packet` is an error, after which the decoder is unusable (the caller drops the connection).
- **Tests:**
  - The remaining-length vectors from the spec: 0 → `00`, 127 → `7F`, 128 → `80 01`, 16383 → `FF 7F`, 16384 → `80 80 01`, 2097151 → `FF FF 7F`, 2097152 → `80 80 80 01`, 268435455 → `FF FF FF 7F`.
  - Exact bytes, in both directions (encode, and decode back to an equal packet):
    - CONNECT 3.1, client id `c`, username `u`, password `p`, keep-alive 60, clean session: `10 15 00 06 4D 51 49 73 64 70 03 C2 00 3C 00 01 63 00 01 75 00 01 70`
    - the same in 3.1.1: `10 13 00 04 4D 51 54 54 04 C2 00 3C 00 01 63 00 01 75 00 01 70`
    - CONNACK accepted `20 02 00 00`; bad credentials `20 02 00 04`
    - PUBLISH QoS 1, topic `a/b`, packet id 10, payload `hi`: `32 09 00 03 61 2F 62 00 0A 68 69`
    - PUBACK 10: `40 02 00 0A`
    - SUBSCRIBE id 1, `a/#` at QoS 0: `82 08 00 01 00 03 61 2F 23 00`
    - SUBACK id 1, granted 0: `90 03 00 01 00`
    - PINGREQ `C0 00`, PINGRESP `D0 00`, DISCONNECT `E0 00`
  - Every packet kind round trips, including a 200 KiB PUBLISH.
  - Two packets in one `feed`; one packet fed a byte at a time; every split point of a three-packet stream.
  - Errors: QoS 2 PUBLISH, PUBREC, a SUBSCRIBE without flags 0x2, a five-byte remaining length, invalid UTF-8 in a topic, a packet over `max_packet`.
  - `topic_matches`: `a/+/c` matches `a/b/c` but not `a/b/c/d`; `a/#` matches `a`, `a/b` and `a/b/c`; `#` matches everything; `a/+` doesn't match `a/b/c`.
- **Size:** about 500 lines.

### DM: The Dyson model: messages and entities

- **Owns:** `plugins/dyson/src/protocol.rs` and `entities.rs` (bodies), `plugins/dyson/src/model_tests.rs`.
- **Build:** §5.4's `protocol.rs` and `entities.rs`: `DeviceState::apply`, the topics and request builders, `render` with the entity table and rendering rules, and `command` with the command table. No I/O. `serde_json::Map` is enough for building JSON.
- **Tests** (in `model_tests.rs`):
  - `apply`: a `CURRENT-STATE` fills `product`; a `STATE-CHANGE` with `[old, new]` pairs merges the new values and keeps fields it doesn't mention; an environment message fills `env`; another `msg` is `Ignored`; bad JSON is an Err; the timestamps are set.
  - libdyson's fixtures (§2.2): `hmax 2805` with `hmod HEAT` and `hsta HEAT` → climate `heat`, `hvac_action` `heating`, target 8 °C (280.5 − 273 = 7.5, rounded half away from zero). After the change to `hmax 2755`, `hmod OFF` and `tilt TILT` → climate `cool`, tilt `on`.
  - If `plugins/dyson/tests/fixtures/*.json` exist (L0), each one parses and renders without an `unknown` product entity.
  - Temperatures: `tact 2930` → `19.9` °C (tenths: 2930 − 2731.5 = 198.5 → 199) and `67.7` °F (198.5 × 9/5 + 320 = 677.3 → 677); `tact 2731` → `-0.1` °C; `hmax 2950` → target `22` °C and `72` °F; `tact OFF` → `unknown` with `dyson_value: "OFF"`.
  - The fan: `fmod AUTO` with `fnsp AUTO` → `on`, `percentage` null, `preset_mode` `auto`; `fmod OFF` → `off`, `percentage` 0; `fnsp 0007` → 70.
  - Disconnected → every entity except `_connected` is `unavailable`; `_connected` is `off` with `last_error`.
  - Every row of the command table, including: `set_percentage 35` → `fmod FAN, fnsp 0004`; `set_percentage 0` → `fmod OFF`; `set_percentage 101` → an error; `set_hvac_mode heat` when `fmod OFF` → `fmod FAN, hmod HEAT`, and when `fmod AUTO` → only `hmod HEAT`; `set_temperature 70` in °F → `hmod HEAT, hmax 2941`; `30` in °C → `hmax 3030`; `0` in °C → an error naming 1–37 °C; `set_temperature` with `hvac_mode: cool` → `hmod OFF` (plus `fmod FAN` if off) then `hmax`, without `hmod HEAT`; `fan.oscillate` with a string → an error; `switch.turn_on` on the tilt sensor → `does not support`.
  - `state_set` produces exactly `{"msg":"STATE-SET","time":"2026-11-08T14:45:00Z","mode-reason":"LAPP","data":{"hmod":"OFF"}}` for that time; `mqtt_time` is UTC whatever the time zone.
  - `Ids::new("evelyn_s_room")` gives the nine ids in §5.4; `role` finds each, and `None` for another id.
- **Size:** about 550 lines.

### U: The web UI's entity page

- **Owns:** `crates/lar-api/src/ui/mod.rs` (route additions and handlers only), `crates/lar-api/src/ui/controls.rs` (new), `crates/lar-api/templates/entity.html` (new), `templates/status.html`, `crates/lar-api/tests/ui_entities.rs` (new). If `FakeHub` lacks something, it's a contract change request.
- **Build:** §5.7. Put the control logic in `controls.rs` as two pure functions the tests can call directly: one builds the list of controls for an entity (from its `State` and the owner's actions), one turns a submitted form into `data` or an error. The templates follow the existing ones (`base.html`, `field.html`, the CSRF hidden input).
- **Tests** (with `FakeHub`, as `tests/ui.rs` does):
  - The status page links each entity to its page.
  - A climate entity with `hvac_modes` and `min_temp`/`max_temp`: the page shows a select with the three modes and a number input with min, max and step; posting `climate.set_hvac_mode` with `v=off` makes exactly one `hub.call` with target the entity and data `{"hvac_mode":"off"}`, then redirects to `?done=climate.set_hvac_mode`.
  - `set_temperature` with `v=70` sends the number 70 (not the string); `v=200` is `400` and nothing is called.
  - A select value not in its options is `400`.
  - An action the owner didn't register (`climate.set_humidity`) is `400`.
  - The fallback textarea: `{"a": 1}` passes through; `[1]` and broken JSON are `400`.
  - A wrong or missing CSRF token is rejected; a token request passes, as elsewhere.
  - A `HubError::Failed` from the call shows the error on the page.
  - An unknown entity is `404`.
  - A `switch` entity shows on/off buttons; a sensor shows no controls.
- **Size:** about 450 lines.

### IM: Import logic

- **Owns:** `plugins/dyson/src/import.rs` (bodies), `plugins/dyson/src/import_tests.rs`.
- **Build:** §5.6's functions.
  - **`from_ha_config_entries`:** parse `{"data":{"entries":[…]}}`. Keep entries whose `domain` is `dyson_local` and whose `data` has `serial` and `credential`. `device_type` becomes `product_type` (`455A` → `455`); an empty or missing `host` becomes `None`. Skip, with a note, entries that have `auth` (cloud accounts), and entries of other device types (the note names the type). An entry with `disabled_by` set is kept, with a note saying HA has it disabled. No `dyson_local` device at all is an Err.
  - **`from_wifi`:** the SSID must be `DYSON-<serial>-<type>`, where `<serial>` matches the §5.4 serial rule and `<type>` is 3 digits plus an optional capital letter. SHA-512 comes from `ring::digest`; base64 (standard alphabet, padded) is written by hand in about 20 lines.
  - **`render`:** exactly this shape, with names, serials, hosts and product types as JSON strings (valid YAML), devices in the given order, and a device without a host written as `host: ""` followed by `  # TODO: the Dyson's IP address`:
    ```yaml
    # Imported by `lar import dyson` from <source> on 2026-11-09.
    # Lar's web UI edits this file as text. The credentials are in secrets.yaml.
    temperature_unit: fahrenheit
    devices:
      - name: "Evelyn's Room"
        serial: "AB1-US-ABC1234A"
        credential: !secret dyson_evelyn_s_room_credential
        product_type: "455"
        host: "192.168.68.61"
    ```
    The secrets list holds `(secret_name(name), credential)` for each device.
- **Tests:**
  - A realistic `core.config_entries` written in the test: two `dyson_local` devices (one with an empty host), one `dyson_local` cloud-account entry, one disabled entry, and one other domain. The result is three devices with the right fields and notes for the cloud account and the disabled entry.
  - libdyson's vector from §2.2 gives exactly that serial, type and credential.
  - Bad SSIDs (`DYSON-XX-455`, `NETGEAR`, a lowercase serial) are Errs.
  - `render` matches the expected text byte for byte, and parsing it as `DysonConfig` (with the `!secret` lines substituted) gives back the devices. A name with a double quote is escaped correctly.
  - `merge` replaces by serial and keeps the order.
  - No credential appears in any `Debug` output or error.
- **Size:** about 350 lines.

### CS: `lar states`

- **Owns:** the `states` function in `crates/lar/src/cli.rs` (F0's stub), `crates/lar/tests/states.rs`.
- **Build:** `GET /api/states` with the existing helpers in `cli.rs`. An entity matches when its id, or its object id, starts with `prefix`; no prefix matches everything. Print aligned columns sorted by id: entity, state, last changed (local time, as `run` prints it). With `--attributes`, or when exactly one entity matches, print each entity's attributes below it as indented, pretty JSON. Exit 0 with matches, 1 with none ("no entity matches <prefix>"), and 2 when Lar can't be reached, as §5.10 of the Phase 1 plan defines.
- **Tests** (against `lar_api::router` with `FakeHub` on a loopback port, as `tests/cli.rs` does): `office` matches `climate.office` and `sensor.office_temperature` but not `sensor.backoffice`; `climate.of` matches `climate.office` only; one match prints attributes; `--attributes` prints them for every match; no match exits 1; no server exits 2.
- **Size:** about 150 lines.

### G: Golden test of Wakeup

- **Needs:** F0 merged, and L0.1 done (with §5.8 patched if needed).
- **Owns:** `dev/live-config/automations/wakeup.yaml` (exactly §5.8), `crates/lar-automation/tests/wakeup.rs`.
- **Build:** load the file with `load_automation_file` and run it in a **simulated house**: a real `StateMachine` and `Bus`, plus a fake dispatcher that behaves like two Dysons. `tests/midnight.rs` is the model to copy. All waits use paused time.
  - `dyson.refresh` succeeds, or fails.
  - `climate.set_hvac_mode` arrives as **one call with both targets**. Each target is handled on its own: it turns `off` 1 s later, or ignores the command, or errors. If any target errored, the call returns an error naming it, after the others were handled (D19).
  - `notify.ntfy` records the message, or fails.
- **Scenarios** (assert the exact call sequence, the alert and the outcome):

  | # | Setup | Calls, in order | Alert | Outcome |
  |---|---|---|---|---|
  | 1 | both `heat`; both obey | refresh, set_hvac_mode | none | Ok, finished within 5 s |
  | 2 | both already `off` | refresh, set_hvac_mode once | none | Ok |
  | 3 | both `cool` (heat off, fan on) | refresh, set_hvac_mode once | none | Ok |
  | 4 | office ignores every command | refresh, set_hvac_mode × 3 | one, at least 90 s after the start, message contains `office: heat` | Ok |
  | 5 | office's target errors on attempt 1, then obeys | refresh, set_hvac_mode × 2 | none | Ok; the trace has `ErrorContinued` at `actions/1/repeat[1]/sequence/0` |
  | 6 | office is `unavailable` and its target always errors; Evelyn's obeys | refresh, set_hvac_mode × 3 | one, message contains `office: unavailable` (D18) | Ok |
  | 7 | refresh fails; both obey | refresh (error, continued), set_hvac_mode | none | Ok |
  | 8 | office ignores, and ntfy fails | refresh, set × 3, notify (error, continued) | the notify fails | Ok |
  | 9 | a second `run_now` while run 1 is going | nothing from the second | | the second is `AlreadyRunning` |
  | 10 | the time trigger through `Runner::start`, `FakeClock` from 2026-10-31T12:00Z, America/Los_Angeles | | | fires at 2026-10-31T13:45Z (PDT), then at 2026-11-01T14:45Z (PST; DST ended that morning); `RunRecord.scheduled` is each instant |

- **Size:** about 400 lines, mostly the simulated house and tables.

---

## 8. Wave 2 (3 chunks; MQ2 and MD start as soon as MQ1 merges)

### MQ2: The MQTT client

- **Needs:** MQ1 merged.
- **Owns:** `crates/lar-mqtt/src/client.rs`, `crates/lar-mqtt/tests/client.rs`.
- **Build:** §5.3's client, with one **driver task** (`tokio::spawn`) per connection that owns the `TcpStream`.
  - **`connect`:** TCP connect and CONNACK both within `connect_timeout` (otherwise `Timeout("CONNACK")`); `set_nodelay(true)`; CONNECT with clean session; a CONNACK code other than `Accepted` is `Refused(code)`. Commands go over an mpsc channel (capacity 16); messages over another (capacity 64).
  - **The driver's loop** (`tokio::select!`):
    - **Socket reads** (8 KiB buffer) go through the `Decoder`. A PUBLISH is forwarded to `Events`, after sending a PUBACK when it's QoS 1. A PUBACK, SUBACK or UNSUBACK completes the waiting call with the same packet id; PINGRESP clears the ping deadline. An unexpected packet type is a `Protocol` error; end of stream is `Closed`.
    - **Commands:** publish and subscribe take the next free packet id (1–65535, wrapping and skipping ids in use) and register a oneshot with a deadline of `ack_timeout`. A QoS 0 publish completes once written. Every write has `ack_timeout` as its own deadline (`Timeout("write")`).
    - **Keep-alive:** when nothing has been sent for `keep_alive`, send PINGREQ and expect PINGRESP within `ack_timeout`.
    - **Any deadline missed** ends the connection with `Timeout(<what>)`.
  - **When the connection ends,** for whatever reason: every waiting call gets the error, `Events` yields it once and then `Closed`, and `Client` methods fail with `Closed` at once.
  - When every `Client` is dropped, the driver sends DISCONNECT and ends. When `Events` is dropped, the driver keeps going and drops incoming messages with a debug log.
  - Log at `debug` only, and never the password.
- **Tests** (real time; a scripted fake broker inside the test file, built on `lar_mqtt::packet`, on `127.0.0.1:0`; short timeouts such as 300 ms):
  - Connect with 3.1 and with 3.1.1: the broker sees the right protocol name, level, client id, username and password.
  - A refusal with code 4 → `Refused(BadCredentials)`. No CONNACK → `Timeout("CONNACK")` within `connect_timeout`.
  - Subscribe → the granted QoS; a refused filter → `None`.
  - Publish QoS 0 arrives; QoS 1 returns after the PUBACK; no PUBACK → `Timeout("PUBACK")`, and then `Events` yields that error.
  - The broker sends a QoS 1 PUBLISH → the client answers PUBACK with the same id, and the message arrives.
  - A keep-alive of 1 s: the broker sees a PINGREQ after about 1 s of quiet; if it never answers → `Timeout("PINGRESP")`.
  - The broker closes the socket → `Events` yields an error, then `Closed`; `publish` → `Closed`.
  - `disconnect()` → the broker sees DISCONNECT, then end of stream.
  - 100 messages in a burst arrive in order.
  - `ConnectOptions`' `Debug` doesn't contain the password.
- **Size:** about 550 lines.

### MD: The mock Dyson

- **Needs:** MQ1 merged.
- **Owns:** `tools/mock-dyson/src/lib.rs` (bodies), `src/sim.rs`, `tests/mock.rs`.
- **Build:** §5.5. One task accepts connections; each client gets a task. Build the device's JSON with `serde_json`, independently of the plugin's code (§3.2).
- **Tests** (MQ2 is built at the same time, so don't use `lar_mqtt::connect`: write a small test client in `tests/mock.rs` that speaks raw packets with `lar_mqtt::packet` over a `TcpStream`; E and DC exercise the mock with the real client later):
  - Wrong password → code 4; a protocol level not allowed → code 1; a 24-character client id at level 3 → code 2.
  - A subscription to another serial's topic is refused.
  - `REQUEST-CURRENT-STATE` → `CURRENT-STATE` with every field of the initial state.
  - `STATE-SET` with `hmod OFF` → PUBACK, then, after the apply delay, `STATE-CHANGE` with `hmod ["HEAT","OFF"]`, `hsta ["HEAT","OFF"]`, and unchanged fields as `[x, x]`.
  - `ignore_state_set(true)`: PUBACK, and no change.
  - `go_silent(true)`: no PINGRESP.
  - `drop_clients()` closes the client.
  - `set_max_clients(Some(1), false)`: a second client gets code 3; with `kick_oldest` the first is closed and the second works.
  - `commands()` lists what was sent; `set_env` shows up in the next environment answer.
  - The binary prints `LISTENING <serial> <addr>` for two `--device` flags.
- **Size:** about 500 lines.

### IC: `lar import dyson`

- **Needs:** IM merged.
- **Owns:** `crates/lar/src/import.rs`, `crates/lar/tests/import.rs`.
- **Build:** §5.6's command.
  - **Config directory** from `--config` or `LAR_CONFIG`; it must exist. No running Lar is needed.
  - **`--from <file>`** (or `-` for stdin) → `from_ha_config_entries`. Each `--host SERIAL=HOST` fills or overrides that device's host; an unknown serial is an error. Print the notes.
  - **`--wifi-ssid`** reads one line from stdin as the Wi-Fi password (say in `--help` that it's visible as typed) → `from_wifi`.
  - **An existing `plugins/dyson.yaml`:** if it starts with `import::HEADER`, load it with `lar_config::load_plugin` (secrets resolved), parse and `validate` it, and `merge` the new devices into it. The unit stays as it was unless `--temperature-unit` is given. A hand-written file is refused ("plugins/dyson.yaml was written by hand; use --force to replace it") unless `--force` replaces it.
  - **Otherwise** the unit is `--temperature-unit`, or celsius.
  - **Write** with `lar_config::write::set_secrets`, then `write_plugin_file`. The source in the header is `Home Assistant (dyson_local)` or `the Wi-Fi sticker`.
  - **Print** one line per device (name, serial, host, or "host missing") and, when a host is missing, the exact `--host` flag to add. End with: "Run `lar check`, then restart Lar to load it (for the service: `launchctl kickstart -k gui/$(id -u)/dev.lar.hub`)."
  - **Exit** 0 on success, 1 otherwise. A credential is never printed.
- **Tests** (a temporary config directory; the command run as the real binary, as `tests/cli.rs` does):
  - From a file and from stdin; `--host` fills a missing host; an unknown serial in `--host` → exit 1.
  - `secrets.yaml` gets mode 0600 and the two names; the plugin file passes `lar check`.
  - A second import merges by serial; a hand-written file is refused, then replaced with `--force`.
  - The Wi-Fi route with libdyson's vector gives the right credential in `secrets.yaml`.
  - The output never contains a credential or the Wi-Fi password.
- **Size:** about 300 lines.

---

## 9. Wave 3

### DC: The Dyson plugin: connections, actions, health

- **Needs:** MQ2, DM and MD merged.
- **Owns:** `plugins/dyson/src/lib.rs` (bodies), `plugins/dyson/src/link.rs`, `plugins/dyson/tests/plugin.rs`.
- **Build:**
  - **`setup`:** parse and `validate` the config. For each device, `Ids::new(slugify(name))`; declare every device's entities (`Ids::descs`) and the actions (`ENTITY_ACTIONS` as entity actions, plus the service `dyson.refresh`). No network.
  - **`run`:** one task per device (`link.rs`), plus a health task. Each device's loop (D16):
    1. Connect with `lar_mqtt::connect`: username the serial, password the credential, `random_client_id("lar-")`, the configured protocol, keep-alive 60 s.
    2. Subscribe to the status topic at QoS 0; publish both requests at QoS 0.
    3. Wait up to `first_state` for a `CURRENT-STATE`; otherwise it's an error ("no state from <name>").
    4. Mark the device connected and publish its entities (`entities::render`).
    5. Then loop over: incoming messages (`apply`, then publish the device's entities); the environment timer (publish the environment request); the silence watchdog (no Dyson message for `silence` → error "no messages from <name> for <n>s"); a reconnect request (ignored while connected); cancellation (`disconnect()`, then return).
    6. On any error: mark it disconnected with `last_error`, publish, and back off (`backoff_base` doubling to `backoff_max`, ±20 % jitter, reset after 60 s connected). A reconnect request cuts the backoff short.
    7. A refusal for bad credentials or not authorized keeps the device down, with `last_error` "the credential was refused", and retries only at `backoff_max`.
  - **`call`:**
    - **Entity actions:** for each target, find its device and `Role`. Build the fields with `entities::command` (an error is `BadData`). If the device isn't connected, send a reconnect request and wait up to `connect_wait` for it (D16). Then publish `state_set` at QoS 1 to the command topic; the action is done at the PUBACK (D19). Try every target, then return an error naming each target that failed (`"climate.office: not connected (connection refused)"`), or `Value::Null`.
    - **`dyson.refresh`:** for every device at once (`futures_util::future::join_all`): connect on demand, publish both requests, and wait up to `refresh_wait` for a newer `CURRENT-STATE`. Return `{"devices": <how many answered>}`, or an error naming each that didn't.
  - **Health** (D20), recomputed when a connection changes and every 10 s: `Ok` when every device is connected; `Degraded("reconnecting to <names>")` while every disconnected device has been down less than `outage_grace`; otherwise `Down("<name>: <last error>; …")` naming each one down that long.
  - Every error and log line goes through a redactor that holds the credentials.
- **Tests** (against two `mock-dyson`s on loopback, real time, `with_test_timings` with short values: backoff 50 ms to 500 ms, `first_state` 1 s, `connect_wait` 2 s, `refresh_wait` 1 s, `outage_grace` 500 ms, environment interval 300 ms, silence 1 s):
  - `setup` declares 9 entities per device and the 12 actions, with no network (a config pointing at a closed port still sets up).
  - Both connect; with `temperature_unit: fahrenheit`, `climate.office` is `heat` and `sensor.office_temperature` is `67.7`; health is `Ok`.
  - `climate.set_hvac_mode off` on both → both mocks get `fmod OFF`; both climates turn `off` within 1 s.
  - Two targets with one mock stopped → the error names only that entity; the other mock got its command.
  - Connect on demand: stop a mock, wait until its device is disconnected, restart a mock on the same port, then call → it succeeds within `connect_wait`.
  - `drop_clients` → `unavailable`, health `Degraded`, then reconnected and `Ok`.
  - `go_silent` → the watchdog reconnects.
  - Outage longer than `outage_grace` → health `Down` naming the device; after recovery `Ok`.
  - Wrong credential → `last_error` "the credential was refused" and `Down` after the grace period, and the credential appears nowhere.
  - `set_env("tact", "2980")` → the temperature sensor updates within two environment intervals.
  - `dyson.refresh` → `{"devices": 2}`; with one mock silent → an error naming it.
  - Capture the log (as Home Connect's tests do): no credential in any line.
  - `dyson_live` (`#[ignore]`): reads a plugin file path from `LAR_DYSON_LIVE_CONFIG`, connects read-only (no `STATE-SET`), and prints each device's entity states.
- **Size:** about 650 lines.

---

## 10. Wave 4

### E: End to end through the real binary, CI, and footprint

- **Needs:** every earlier card merged.
- **Owns:** `crates/lar/tests/dyson_e2e.rs`, `crates/lar/tests/live_config_e2e.rs`, `dev/live-config/plugins/dyson.yaml`, `dev/live-config/secrets.yaml.example`, `dev/ci-config/**`, `.github/workflows/ci.yml`, `budgets.toml`, and the Phase 2 section of `bench/BASELINE.md`.
- **`dev/live-config`:** `plugins/dyson.yaml` in the import format (§7 IM) with `temperature_unit: fahrenheit`, the two devices, `credential: !secret dyson_<slug>_credential`, and hosts `192.0.2.10` and `192.0.2.11` (documentation addresses) until wave 5 puts in the real ones. Add the two secrets to `secrets.yaml.example`.
- **`live_config_e2e.rs`:** its temporary copy of `dev/live-config` must not try to reach the documentation addresses. Point the copied `dyson.yaml` at two in-process `mock-dyson`s, and keep its midnight test as it is.
- **End-to-end test `dyson_e2e.rs`** (real time, under 60 s):
  1. Start two `mock-dyson`s and `mock-ntfy` in-process.
  2. Write a temporary config from `dev/live-config`: the dyson plugin pointed at the mocks (`host: 127.0.0.1`, `port`), fake secrets, the monitor's `report_every_run_until` far in the future, and in `wakeup.yaml` the `"00:00:30"` changed to `"00:00:02"`.
  3. Start the real binary; wait for `READY`.
  4. `lar states office` lists `climate.office` as `heat`.
  5. `lar call climate.set_hvac_mode --target climate.office --data '{"hvac_mode":"cool"}'` exits 0, and the office mock has `hmod OFF`. Put it back to heat with `climate.set_hvac_mode heat`.
  6. `POST /ui/entities/climate.evelyn/call` with the API token and `action=climate.set_hvac_mode`, `v=off` → 303, and that mock has `fmod OFF`.
  7. Reset both mocks to heating. `lar run wakeup` exits 0; both mocks got a `STATE-SET`; ntfy got only the monitor's report.
  8. Reset, set the office mock to `ignore_state_set(true)`, and `lar run wakeup` again: ntfy got "🔥 Heater still on" with `office: heat`.
  9. `drop_clients()` on one mock: `binary_sensor.office_connected` goes `off`, then back `on` within 5 s.
  10. SIGTERM; the process exits 0 within 5 s.
- **CI:**
  - `dev/ci-config` gets `plugins/dyson.yaml` pointed at `127.0.0.1:18831` and `:18832`, with fake credentials inline (CI has no `secrets.yaml`), and a copy of `wakeup.yaml`. A test checks that the copy matches `dev/live-config`'s byte for byte.
  - The `footprint` job builds and starts `mock-dyson` with two `--device` flags, next to `mock-ntfy` and `mock-cloud`, the same way `mock-cloud` is started.
  - Check the workflow with `actionlint` if it's installed.
- **Footprint** (Mac, quiet machine, nothing else building; the orchestrator starts `mock-dyson` for the idle run):
  - `cargo xtask size`, `cargo xtask startup --config dev/ci-config`, and `cargo xtask idle --duration 10m --config dev/ci-config`.
  - Update `budgets.toml`'s `aarch64-apple-darwin` baseline, and add a "Phase 2" section to `BASELINE.md`: size, startup and idle against Phase 1, plus the size of `lar-mqtt` and `lar-plugin-dyson` (with `cargo bloat --profile bloat --crates`) against what `rumqttc` would have cost (built in a scratch crate outside the workspace, then deleted).
- **Size:** about 450 lines.

---

## 11. Wave 5: Going live (main session with Jim)

Each step is small; stop and fix anything that surprises. Nothing turns a heater on or off without Jim's go-ahead.

1. **Import.** `lar import dyson --from "~/Library/Application Support/Lar/ha-config-entries.json" --temperature-unit fahrenheit --config "~/Library/Application Support/Lar"`, with `--host` for any device L0.2 found without one. Then delete `ha-config-entries.json`. (If the HA file couldn't be had, use the Wi-Fi sticker route for each Dyson.) The plugin file holds no secrets (credentials are `!secret` references), so copy it to `dev/live-config/plugins/dyson.yaml`, replacing E's documentation addresses with the real hosts.
2. **Upgrade the service.** `lar check`; build `--release`; copy the binary to `~/.local/bin/lar`; `lar service install --config "…/Lar"` again.
3. **Read-only smoke test.** `lar states office` and `lar states evelyn`: compare temperature, heat mode, fan and night mode with HA's UI and the devices. Leave both connected for 10 minutes and check in HA that its Dyson entities stay available (the second connection, live).
4. **Control test** (Jim present): on each Dyson, from the UI's entity page, switch night mode on and off; from `lar call`, set the climate to `cool` and back to what it was. Check each change on the device or in the Dyson app.
5. **Measure** with the real Dysons and Home Connect connected: `cargo xtask idle --duration 10m --config "…/Lar"`, added to `BASELINE.md` against main plan §3's ≤ 20 MB.
6. **The automation files.** Copy `wakeup.yaml` to `…/Lar/automations/`. Write `bedtime_heaters.yaml` from L0.1's record of Bedtime's heater steps (19:30), ported to Lar's entities, with a confirm-and-alert step in §5.8's style if they turn heat on; add it to `dev/live-config` too, and run `lar check`. Set the monitor's `report_every_run_until` to the cutover date plus 7 days (it applies to every automation, so the midnight reports come back for that week too). Restart Lar.
7. **Cutover** (only with Jim's go-ahead). Jim turns off HA's Wakeup and removes the heater steps from HA's Bedtime, keeping its light steps. If L0 found that the Dysons take only one connection, also follow §14's fallback now.
8. **The exit run.** Either, with the heaters on in the evening and Jim watching, `lar run wakeup`; or let 06:45 do it. Check the trace in the UI and the push. Bedtime's heater steps run at 19:30 the same day.
9. **The first week.** A push after every run; look at any failure's trace.
10. **Write back to the main plan:**
    - §3: Phase 2's numbers.
    - §4.2: done, with the L0 answers (MQTT version, second connection).
    - §5.3: `fan` and `climate` entities now exist.
    - §5.4: the entity page (D23).
    - §5.5: `lar-mqtt` and `tools/mock-dyson`.
    - §5.6: the MQTT row becomes `lar-mqtt` (D15); `rumqttc` is no longer planned.
    - §6: Phase 2 done.
    - §11: what Jim provided.

**Rolling back** at any point: turn HA's Wakeup back on and put back Bedtime's heater steps, delete `wakeup.yaml` and `bedtime_heaters.yaml` from Lar's config, and restart Lar. The `dyson` plugin can stay; it only reads unless asked.

---

## 12. Exit checklist

- [x] Every agent wave (0–4) merged; `cargo test --workspace --all-features`, clippy and `cargo deny check` are clean on macOS, with no change to `deny.toml` (2026-11-08: 710 passed, 6 ignored).
- [ ] G's ten scenarios and E's end-to-end test pass (done locally); CI is green (not pushed yet).
- [x] L0's answers are recorded in §2.4.
- [ ] Both Dysons are connected in Lar, and their states match HA's (§11 step 3).
- [ ] Both are controlled once from the web UI and once from `lar call` (§11 step 4).
- [ ] **Wakeup turned both heaters off once on Lar, with HA's Wakeup off.** The trace is in the UI, and the push arrived.
- [ ] Bedtime's heater steps ran once on Lar (or Jim dropped them).
- [ ] A week of mornings, each run checked; failures (if any) explained.
- [ ] Footprint with the real Dysons and Home Connect is in `BASELINE.md` and inside main plan §3's budgets.
- [ ] The main plan is updated (§11 step 10).

---

## 13. What Jim needs to provide

**Before wave 0's L0 (none of it is needed for the agent waves, which run against mocks):**
- **HA's Dyson entries:** a copy of `/config/.storage/core.config_entries` on the Mac (L0.2), or else each Dyson's Wi-Fi sticker (SSID and password).
- **OK to install the `mosquitto` client tools** with Homebrew, for the probe (L0.3).
- **The two Dysons' IP addresses reserved** in the Deco app, if HA's entries have no host.
- About 10 minutes during the probe to watch HA's Dyson entities, and optionally to toggle night mode from the Dyson app.

**For wave 5:**
- Being there for the control test (§11 step 4).
- **The go-ahead to turn off HA's Wakeup and remove Bedtime's heater steps** on cutover day.

---

## 14. Risks

| Risk | Mitigation |
|---|---|
| F0 gets a contract wrong, and the wave 1 agents build on it | The contracts are written out here; the orchestrator reviews F0 closely; changes go through the orchestrator |
| `lar-mqtt` has a bug that `mock-dyson` mirrors, since both use its codec | MQ1's exact byte vectors from the spec; L0's probe and wave 5's read-only smoke test against the real devices before any command is sent |
| The Dysons accept only one MQTT connection, or a new one kicks HA's | Found in L0, before any code depends on it. Fallback: at cutover, disable HA's two `dyson_local` entries. "Close shade if room cool" then loses its temperature until Phase 5 moves it to Lar; Jim chooses between that and delaying the cutover |
| The Dysons need MQTT 3.1.1 rather than 3.1 | `lar-mqtt` speaks both; L0 sets the default |
| A Dyson's DHCP address changes | Reserved addresses (D22); the connection alert (D20) says which one is unreachable; mDNS discovery later |
| A heater drops off Wi-Fi overnight and Wakeup can't reach it | Connect on demand (D16), three attempts, then an alert that names it (D18); the monitor also alerts after 12 minutes of any outage (D20) |
| A stale state hides a heater still on | D18: only `off` or `cool` count as confirmed; `dyson.refresh` before acting; the silence watchdog |
| Dyson firmware changes the local protocol | It has been stable since libdyson was written; `dyson_live` and the probe give a quick check; HA's integration would break the same way, so the community notices fast |
| Credentials leak through the import or the logs | They're only in `secrets.yaml` (mode 0600); every type that holds one redacts its `Debug`; tests check logs and output; the HA file copy is deleted after import |
| Parallel agents fill the disk or the memory | At most 3 at once, one target directory each, deleted after merging, `df -h` before each batch, no release builds before E |

---

## 15. Progress log

**2026-11-08: waves 0–4 merged on `main`** (F0, MQ1, DM, U, MQ2, MD, IM, CS, G, IC, DC, E; Sonnet agents in worktrees, at most 3 at once). Whole workspace: fmt, clippy `-D warnings`, `cargo deny check` clean; `cargo test --workspace --all-features --no-fail-fast` 710 passed, 6 ignored.

Decisions and deviations the orchestrator accepted:
- **L0 ran on 2026-11-08** (§2.1, §2.4): the ids are `climate.evelyn` / `climate.office`, and §5.8, both `wakeup.yaml` copies, both `dyson.yaml` files and the tests were patched. HA's entries give hosts 192.168.68.56 (Evelyn) and .57 (Office). MQTT 3.1 and 3.1.1 both work, a second connection coexists with HA's, and real payloads are fixtures now.
- F0: `--host` is one repeated flag for both import forms; "exactly one `--host` with `--wifi-ssid`" is checked at runtime by IC.
- DM: `render` has no host parameter, so DC adds the `host` attribute on `binary_sensor.<p>_connected` after rendering. An unsupported action's error is `<entity id>: <role label> does not support <action>`.
- IM's duplicated serial/product-type helpers were folded into `config.rs` (`pub(crate)`).
- DC: the MQTT connect and ack timeouts follow `Timings::first_state` and `refresh_wait` (10 s and 5 s in production, as lar-mqtt's defaults).
- E: `dyson_live` now takes a config directory (`LAR_DYSON_LIVE_CONFIG`) and resolves `!secret`; `lar-config` became a dev-dependency of the plugin. Startup and idle were measured on API port 18124 because the live service holds 8124. The `rumqttc` size comparison was skipped (needed network and a large build).
- Footprint on the Mac with mocks (`bench/BASELINE.md`, Phase 2): binary 5.82 MB (+4.8 %), READY p50 12 ms, idle RSS p50 5.36 MB; `lar_mqtt` 24 KiB and `lar_plugin_dyson` 102 KiB of `.text`. The real-device measurement is wave 5 step 5.

**2026-11-08, wave 5 steps 1–3 done, step 4 half done:**
- **Step 1:** `lar import dyson` wrote the live `plugins/dyson.yaml`, and `ha-config-entries.json` was deleted.
- **Step 2:** the service runs the Phase 2 binary. Upgrading has two traps. Never `cp` over `~/.local/bin/lar`, because the next exec is SIGKILLed for an invalid code signature; `rm` it first. And macOS **Local Network** privacy blocked the service from reaching the Dysons ("No route to host") until Jim allowed `lar` and the service was restarted.
- **Step 3:** Lar matches HA on every Dyson entity, apart from VOC readings taken at different moments. 10 minutes with Lar and HA both connected: no Lar reconnects, no HA entity unavailable, and HA followed Lar's changes.
- **Step 4 (Evelyn, from `lar call`):** fan on and off, night mode on and off (it needs the fan on, §2.2.1), and `climate.set_hvac_mode: off` all worked.

Next: step 4 for Office and from the web UI's entity page, then step 5 (idle measurement) and step 6 (automation files).
