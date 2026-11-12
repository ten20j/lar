# Lar: a tiny Home Assistant–style hub in Rust (plan)

*Working name. "Lar" comes from the Lares, the Roman guardian spirits of the household. The final name is still to be decided (§12).*
*Drafted 2026-11-07 from Jim's live Home Assistant 2026.9.4 config. Revision 2: **no sidecars**. Z-Wave and HomePod audio become future native Rust projects (§7). Revision 3: **midnight tasks first, then Dyson**, both ahead of comfort, Z-Wave and HomePod announcements. Revision 4: **lighter rollout**. There's no shadow phase: Lar runs the midnight tasks on its own once, then we keep an eye on the following nights. Revision 5: a **configuration web UI** (§5.4), small in Phase 1 and complete at the public alpha. Revision 6: **Phase 1 built**, live with Home Connect only (2026-11-08); decisions from the Phase 1 plan written back. Phases 2 onward are still plans. Revision 7 (2026-11-08): Jim accepts Phase 1 as built (Home Connect + ntfy). **Next are Dyson (Phase 2: heaters off in the morning) and TP-Link Deco presence (Phase 3: who is home)**; comfort and everything after it move down one phase, and the LG ThinQ and Pushover go-live moves to Phase 4. Revision 8 (2026-11-08): **history and statistics become Phase 3**, right after Dyson (§4.3). Lar records state changes and keeps long-term statistics in its own SQLite file, so long-term statistics leave the non-goals. Deco presence and everything after it move down one phase (presence 4, comfort 5, public alpha 6, Project Z 7, security 8, Project A 9, announcements 10). Revision 9 (2026-11-10): **Phase 3 done**: history and statistics live since 2026-11-09, with the decisions from [phase-3-plan.md](phase-3-plan.md) (D28–D43) written back to §3, §4.3, §5 and §6. The config key for recording rules is `entities:`, not `sensors:`.*

---

## 1. What we're building

Lar is a single, small Rust program that runs your home's automations and talks to your devices. The concepts will feel familiar to Home Assistant users: entities, states, actions, YAML automations and Jinja-style templates. It is built around three priorities:

1. **Smallest footprint.** The core plus Jim's plugins should idle in a few tens of MB at most, against the 6.4 GB HAOS VM it replaces.
2. **Plugin architecture.** Every device type is a plugin, and a build includes only the plugins you choose.
3. **Runs anywhere.** One file each for macOS, Linux (x86_64, ARM64, ARMv7, Raspberry Pi) and Windows.

**Everything first-party is native Rust.** There's no Node or Python helper process anywhere in Jim's install. Where Rust has no library yet (Z-Wave, AirPlay), we build one from the ground up as a standalone project (§7).

Pitch for launch: *"Home Assistant–style automations in one small binary. Runs on a Pi Zero, or right next to your existing HA."*

### Non-goals (v1)
- Matching HA's 2,000+ integrations. We get coverage through MQTT discovery, ESPHome and an HA bridge instead (§9).
- HA's dashboards, energy dashboard, voice assistant or add-on store. (History graphs and long-term statistics moved into scope in revision 8: Phase 3, §4.3.)
- Full HA API compatibility. We support a documented subset only.

---

## 2. Current state

| Item | Today |
|---|---|
| Host | M1 Mac mini, 8 GB RAM, macOS 26.1 |
| HA | HAOS 2026.9.4 in VMware Fusion, 2 vCPU / 4 GB assigned, **~6.4 GB footprint** (`top`), 2 GB swap in use |
| HA add-ons | Mosquitto, Ring-MQTT (Node), Matter Server, File editor, Z-Wave JS (stopped) |
| Lar | Phases 0–3 are built and Lar runs as a launchd service on the Mac mini. It covers:<br>• the dishwasher's midnight start (since 2026-11-08);<br>• the Dysons' Wakeup and Bedtime heater steps (since 2026-11-08);<br>• history and statistics for every entity (since 2026-11-09).<br>An `lg_thinq` plugin (washer and dryer) was added on 2026-11-10. Jim took the HAOS VM down on 2026-11-09/10, so HA's remaining automations aren't running while it's down. |
| Live problem (2026-11-07) | The Z-Wave JS add-on is stopped, so the 5 alarm door sensors and 2 leak sensors have been `unavailable` since 16:03 UTC. The only USB serial device on the Mac, very likely the Z-Wave stick, is attached to macOS, not the VM. Nothing alerted anyone. |

The outage shows two of Lar's design rules:
- **No USB passthrough.** Lar runs directly on the host and opens `/dev/cu.*` itself.
- **Lar must alert when its own sensors go silent** (§8).

---

## 3. Footprint budget

The targets below were set before any code existed. Phase 0 measured its walking skeleton (core, automations, SQLite store, read-only API, the ntfy plugin over TLS) on Jim's M1 Mac mini on 2026-11-07/08. The details are in [`bench/BASELINE.md`](bench/BASELINE.md). Every target is **confirmed unchanged**: Phase 0's numbers leave plenty of room for the plugins still to come, and CI enforces the ceilings plus a 3 % per-PR growth ratchet (`budgets.toml`).

| Metric | Target | Phase 0 measured (M1, macOS) | Notes |
|---|---|---|---|
| Binary size, Jim's plugin set, stripped | ≤ 15 MB | 4.37 MB (Linux aarch64 musl, size only: under 6 MB) | `cargo bloat` is tracked per plugin |
| Idle memory (RSS), everything Jim runs | ≤ 20 MB | 6.7 MB median over a 6 h soak (peak 10.1 MB, early on) | measured over a 6 h soak that crosses midnight; longer runs are watched in Phase 1's first week. **No helper processes to add on top** |
| Idle CPU | < 0.5 % of one core | 0.001 % | no polling loops where a device can push events |
| Startup until automations are live | < 1 s | 2 ms p50, 5 ms p95 | Phase 1: 8 ms p50 to READY (mock workload) |
| Minimum hardware | Raspberry Pi Zero 2 W (512 MB) | **untested**: no Pi was available, and no Linux build has been run yet | release-tested on it before the claim is made |
| Z-Wave driver (Project Z) | ≤ 3 MB extra memory | n/a | replaces the Z-Wave JS add-on, estimated 100+ MB on Node |
| AirPlay sender (Project A) | ≤ 3 MB extra memory while idle | n/a | replaces pyatv in HA; buffers are freed after each announcement |

**Phase 1 numbers** (details in [`bench/BASELINE.md`](bench/BASELINE.md)). The core, automation engine, web UI and the Home Connect, LG ThinQ, Pushover and ntfy plugins are in; the mock-workload figures have no TLS:

| Metric | Phase 0 | Phase 1 |
|---|---|---|
| Binary size, stripped | 4.37 MB | 5.56 MB |
| Idle RSS, mock workload (p50) | 6.7 MB (6 h soak median) | 4.64 MB |
| Idle RSS with the real Home Connect stream over TLS (p50 / max, 10 min) | n/a | 8.47 / 11.26 MB |
| Startup to READY (p50) | 2 ms | 8 ms |
| Idle CPU | 0.001 % | 0.003 % |

The two idle-RSS rows are not like for like: Phase 0's was a 6 h soak with the ntfy stream over TLS, Phase 1's is a short mock run.

**Phase 3 numbers** (history on; details in [`bench/BASELINE.md`](bench/BASELINE.md)):

| Metric | Phase 2 | Phase 3 |
|---|---|---|
| Binary size, stripped | 5.82 MB | 6.19 MB (`lar_history` is 117 KiB of code) |
| History's own cost, CI workload, history on vs off | n/a | +0.64 MB physical footprint (target: under 1 MB) |
| Idle RSS, live config (p50 / max, 10 min) | 7.09 / 14.73 MB | 12.71 / 16.30 MB, with the LG plugin added in between and the HA VM down; not like for like |
| Startup to READY (p50, CI workload) | n/a | 133 ms with history on or off |
| Idle CPU, live | 0.038 % | 0.038 % |


**How we hit the targets:**
- A single-threaded `tokio` runtime by default.
- TLS through `rustls` with `ring`; no OpenSSL.
- Every plugin is an optional cargo feature.
- The web UI is assets embedded in the binary; there's no JS runtime on the server.
- Release builds use fat LTO with `codegen-units = 1`, `strip` and **`opt-level = "z"`** (Phase 0, X1: 21 % smaller than `s` on macOS and 8.5 % smaller on aarch64 Linux, with nothing more than 15 % slower). The bundled SQLite is trimmed with compile flags.
- Linux release builds are static musl binaries using the system allocator (Phase 0, X3).
- `panic = "unwind"` is kept on purpose, so a panicking plugin is restarted instead of taking the alarm down.
- **A CI gate fails any PR that grows binary size or idle memory past budget.** A public dashboard shows the numbers over time.

---

## 4. What Lar must replace (Jim's house is user #1)

### 4.1 Midnight tasks (Phase 1)
**Status (2026-11-08):** live for the dishwasher; the first run at 00:00 on 2026-11-09 is Phase 1's exit run. Lar starts it through `home_connect`, and alerts go through `ntfy` (Pushover waits for Phase 5). Jim accepts this as Phase 1 (2026-11-08). The dryer part waits for LG's go-live in Phase 5; until then HA starts the dryer from its own "Midnight tasks".

| Step today | Device / API | Lar plugin | Approach |
|---|---|---|---|
| 00:00 daily; the "adult is home" condition is currently disabled | none | core scheduler | DST-safe timing with `jiff` |
| Reload the Home Connect integration (works around stale cloud connections) | Bosch SHX78CC5UC, Home Connect cloud | `home_connect` | Reconnect the event stream and refresh the token automatically, so no reload hack is needed |
| Power on, then start **Auto 2** (or resume if paused), retry ×3, confirm it's running within 2 min, alert if not | Home Connect REST | `home_connect` | Native Rust over the official API |
| Dryer: start if Remote Start is on | LG RV13D4ASJW dryer, ThinQ Connect | `lg_thinq` | Native Rust over the official API with a personal access token; events through LG's MQTT, with polling as a fallback |
| *New:* alert if the dryer didn't start | none | `lg_thinq` + `pushover` | Closes today's silent-failure gap |
| Failure alert | HA's generic `notify.notify` | `pushover` (`ntfy` as a second option) | Pushover supports iOS Critical Alerts (opt-in) |

### 4.2 Dyson heaters (Phase 2, right after the midnight tasks)
**Goal:** Lar turns both heaters off every morning. Jim's priority after Phase 1 (2026-11-08).

**Why next:**
- It only touches the local network, so no cloud account or developer app is needed; the credentials are already saved in HA's config.
- The protocol is small.
- It takes over the daily Wakeup heater control right away.

**Scope is deliberately narrow.** LG ThinQ and Pushover no longer ride along (they move to Phase 5), and LG's MQTT push (D5) moves with them. The plugin brings `rumqttc` in for the Dysons alone.

| Item | Detail |
|---|---|
| Devices | Two Dyson 455 heater/purifiers (Evelyn's room and the office) |
| Protocol | An MQTT broker built into each device, on the local network; JSON messages on `455/<serial>/command` and `455/<serial>/status/current` |
| Credentials | Serial number, local credential and IP, imported from HA's `dyson_local` entries with `lar import`. A `lar dyson login` command (MyDyson email plus one-time code, entered by Jim) comes later, for adding new devices. |
| Entities | fan (on/off, speed, oscillation, auto), heater (heat on/off, target temperature, **current room temperature**), night-mode switch, sensors (temperature, humidity, air quality), tilt sensor |
| Automations that move to Lar | **Wakeup 06:45** (both heaters off) moves completely; this is the must-have. Lar confirms each heater reports heat off within 2 min and sends an `ntfy` alert if not. **Bedtime 19:30**: Lar takes the heater steps (small, same plugin), and HA keeps the light steps until Phase 5. **Close shade if room cool** stays on HA until Lutron goes native in Phase 5. |
| Done when | Both Dysons are controllable from Lar (web UI and `lar` CLI), and **Wakeup has turned both heaters off once on Lar** with HA's copy turned off. Bedtime's heater steps running once is part of the exit too, unless Jim drops them. Then keep an eye on the following mornings. |
| To check early | Whether the Dysons accept a second local MQTT connection while HA's is still open. If not, remove the Dysons from HA when Lar takes over. |

### 4.3 History and statistics (Phase 3, done 2026-11-10)
**Status:** live since 2026-11-09 17:38. The table below is the design. What was built, measured and decided is under "As built" after it, and in full in [phase-3-plan.md](phase-3-plan.md).

**Goal:** Lar keeps a running history of every entity's state, and long-term statistics for its sensors, like HA's recorder, and graphs them in the web UI. Jim's priority after Dyson (2026-11-08). The house is expected to gain many more sensors, so the storage is built for growth from the start.

**Why next:**
- The Dyson sensors (temperature, humidity, air quality, VOC) are Lar's first measurements, and their history only starts once Lar records it.
- It needs no device, cloud account or credentials.

**A core crate, not a plugin.** The recorder needs every state change, its own API routes and its own UI pages, and the plugin API offers none of these. It is `lar-history`, behind a `history` cargo feature (on in Jim's build). This replaces "long-term history is an optional plugin" (§5.1). The recorder, API and UI use only a `HistoryStore` trait, as the state store does with `Store`, so the storage layout or engine can change later without touching them.

| Item | Detail |
|---|---|
| Recording | A second event-bus subscriber next to the state store's. It only sees real changes, because the state machine drops identical updates. If it lags, it records a snapshot of all states and marks a gap. **Recording rules** per entity or glob: `exclude`, `min_interval` (the shortest gap between saved readings) and `min_change` (the smallest change worth saving). HA has no such rules, which is a big reason its database grows to gigabytes. |
| Storage file | `history.db` next to `lar.db` in the config folder (setting `history.path`). SQLite again: it's already in the binary, so there's no new crate. WAL with `synchronous=NORMAL` and a small page cache, on its own writer thread, with writes batched every ~30 s. Losing the last few seconds of history in a power cut is acceptable, so it doesn't pay `lar.db`'s fsync on every write (~4 ms, X2) or queue behind the alarm state. Deleting `history.db` loses history and nothing else. |
| Numeric readings | Stored the way time-series databases store them, inside SQLite. New readings go to an append-only staging table. Once an hour, each sensor's readings are packed into one row keyed by (entity, hour): time gaps and value steps at the sensor's own precision, as varints. That's about 2–4 bytes per reading instead of ~30 for one row per reading, and disk writes stay close to the size of the data. One row per reading would rewrite a 4 KB page per sensor per batch, roughly 100× more writes, which wears out a Pi's SD card. **Lossless:** a reading that doesn't fit the sensor's precision is stored as a full float. A few hundred lines of Rust, no new crate. |
| Text states | Plain rows in a `WITHOUT ROWID` table keyed by (entity, time), with each distinct attribute set stored once, like HA's `state_attributes`. Heater on/off, the dishwasher program and, later, the door sensors change rarely. |
| Statistics | For entities with `state_class: measurement` (the Dyson sensors already set it): time-weighted mean, min and max per 5 minutes and per hour. Computed in memory as readings arrive (about 64 bytes per sensor), so they include readings the recording rules drop; a restart loses only the 5-minute window in progress. The unit is tracked per sensor, so a °C/°F switch starts a new series instead of mixing the two. |
| Retention | Raw readings: `keep_raw`, default 365 days, set per entity or glob, `forever` allowed. 5-minute statistics: 10 days. Hourly statistics: forever, for every sensor. A daily purge deletes by entity and time range. SQLite reuses the freed pages, so the file stops growing once retention is reached and never needs `VACUUM`. |
| Charts | On each entity's own page (no dashboards): server-rendered inline SVG, still with no JavaScript (D6). Inside the raw window the chart draws the readings themselves; when a range has more readings than the chart has pixels, it keeps one min and one max per pixel, so short spikes stay visible. Older ranges use the hourly mean with a min–max band, so graphs go back forever. Range links (1 h, 6 h, 24 h, 7 d, 30 d, 1 y, all) plus earlier and later links; at 1 h and 6 h every reading is its own point. Text states draw as a timeline bar, and `unavailable` shows as a gap. |
| Individual readings | **Every recorded reading can be viewed, not just charted.** A table under the chart lists each reading in the chosen range (time and value; for text states, each change and how long it lasted), newest first, 100 per page, with earlier and later links. Hover tooltips on chart points (SVG `<title>`, no JavaScript). Also the API and `lar history <entity> [--since 24h] [--csv]`. Beyond a sensor's `keep_raw` only the hourly mean, min and max remain, and the table shows those rows instead. |
| API | `GET /api/history/period/{start}` shaped like HA's (`filter_entity_id`, `end_time`), plus `GET /api/lar/statistics`. HA serves statistics only over WebSocket, which waits for Phase 6. |
| Status page | `history.db`'s size and its growth per day, to keep an eye on as sensors are added. |
| HA import (optional) | `lar import history` reads HA's hourly `statistics` table (HA keeps it forever) for the entities Lar has, so graphs reach back to before Lar. Needs a copy of `home-assistant_v2.db` from the VM. |
| Expected size (estimates) | Today, 2 Dysons: ~35 MB a year of raw readings. 200 sensors reporting every 30 s: ~600 MB a year raw, plus ~70 MB a year of hourly statistics. 50 energy circuits reporting once a second would add ~5 GB a year if kept forever, so they'd get a short `keep_raw`. |
| Footprint | Under 1 MB of extra idle RSS (small page cache) and a small binary cost, since SQLite is already linked. Measured against §3 and the per-PR ratchet. |
| Not in Phase 3 | Dashboards or a dashboard builder, the energy dashboard, sums for `total`/`total_increasing` sensors, history in templates, and export to InfluxDB or Prometheus (an optional export plugin later, if a house outgrows SQLite). |
| Done when | Both Dysons' entity pages show history recorded by Lar: individual readings for the last day, and the hourly band beyond the raw window (checked with a short `keep_raw` on a test config). The X2 crash test (100 `kill -9`s during writes) loses at most the last unwritten batch, and the file always opens. The footprint is inside §3. Then keep an eye on size and growth for a week. |
| To check early | Real Dyson change rates (how many readings a day are actual changes), compressed bytes per reading on real Dyson data, and WAL growth and checkpoints on macOS with `synchronous=NORMAL`. |

```yaml
# lar.yaml
history:
  keep_raw: 365d                                # default for every entity
  exclude: ["sensor.*_signal_strength"]
  entities:                                     # was `sensors:`; rules apply to any entity (D35)
    "sensor.*_temperature": { keep_raw: forever }
    "sensor.circuit_*": { keep_raw: 30d, min_interval: 10s }   # per-second energy data, if it ever arrives
```

**As built** (Phase 3 plan, decisions D28–D43):
- **Crate and storage:**
  - **Crate (D28):** `lar-history` is one core crate. The types, the `HistoryReader` trait, the recorder and the chart logic compile without SQLite; its `sqlite` feature adds the store and the HA importer. `lar-api` sees only the trait. The `history` feature is in `lar`'s defaults, and `history: {enabled: false}` turns it off.
  - **Writes (D29):** per-series data is written at most once an hour. Readings and 5-minute statistics go to append-only staging tables every 30 s. At HH:01 each series' hour becomes one compressed block, twelve 5-minute rows and one hourly row.
  - **Block format (D30):** varint time gaps, and zigzag varint steps of the decimal mantissa at the block's scale, with a float escape. Lossless bit for bit, including negative zero.
- **What gets recorded:**
  - **Numeric or text (D31):** an entity is numeric if its domain is `sensor`, `number` or `input_number` and it has a `state_class` or a unit; everything else is text.
  - **Text rows (D32):** written only when the state string changes, with each attribute set stored once.
  - **Series (D33):** a series is (entity, kind, unit), so a unit change starts a new one. **Wave 5:** `unavailable`/`unknown` stays a gap in the entity's current series, because a disconnected Dyson drops its unit and `state_class`.
- **Statistics (D34):** UTC-aligned 5-minute time-weighted mean, min and max. They are computed from every reading, before the recording rules. The partial window is saved on a clean shutdown.
- **Recording rules (D35):** `exclude`, `keep_raw`, `min_interval` and `min_change`. The most specific glob wins.
- **Charts (D37):** raw readings for ranges up to 7 days inside the raw window, otherwise the hourly mean with its min–max band. Points when there are at most 800 readings, otherwise min–max buckets. **Wave 5:** the raw window reaches back to any start until whole hours have actually been purged or imported, so a new sensor's 24 h chart shows its readings.
- **Durability and retention:**
  - **Pragmas (D42):** WAL, `synchronous=NORMAL`, a 512 KiB cache, no `VACUUM`.
  - **Retention (D43):** raw readings per `keep_raw`; 5-minute statistics for 10 days; hourly statistics forever; gaps for 365 days. A purge runs 60 s after start and then daily.
- **Measured:**
  - **Crash test:** 100 `kill -9`s during writes, 0 lost acknowledged batches, `integrity_check` `ok` every time (debug and release).
  - **Disk:** 4.0 bytes per packed reading.
  - **Soak:** 200 sensors changing every 30 s grow about 3.0 MB a day once the 5-minute rows level off, roughly 1.1 GB a year against the ~670 MB estimated. The Dysons cost at most 0.24 MB a day.
  - **Writes:** about 3× the estimate, at 8 pages per batch and about 1,400 per hourly pack, roughly 237 MB of WAL a day at 200 sensors. That is fine on the Mac; look again before an SD card.
  - **Not measured:** real Dyson change rates and a week of live growth. Jim dropped those checks.
- **HA import (D40):** `lar import history --from home-assistant_v2.db` is built and tested, but has not been run on Jim's data.

### 4.4 Presence: who is in the house (Phase 4, TP-Link Deco)
**Goal:** Lar knows who is home, from the Deco mesh's client list, and shows it. Jim's second priority after Phase 1 (2026-11-08). This replaces "a Deco port later": the Deco plugin comes first and `presence_lan` (ARP/ping) becomes only a fallback if the Deco API proves unworkable.

| Item | Detail |
|---|---|
| Devices | The TP-Link Deco mesh (main unit is the router) |
| Protocol | The Deco's **local** web API (the same one its admin page uses): HTTP to the main unit, login with the Deco owner password, request bodies AES-CBC encrypted with a session key and signed with the router's RSA public key. Client list from `admin/client?form=client_list` per Deco, with MAC, name, IP, connection type and online flag. No cloud. Reference: the community `tplink_deco` HA integration (MIT; read for the protocol only, no code copied). |
| Library additions | RustCrypto `rsa` 0.10, `aes`, `cbc` and `md-5` (pure Rust, MIT/Apache). `rsa` 0.10 is patched for the Marvin advisory (RUSTSEC-2023-0071), so `deny.toml` needs no exception. Cost checked against the 3 % per-PR ratchet. |
| Credentials | Router IP and owner password: imported from HA's Deco config entry with `lar import` if present, otherwise typed by Jim into the plugin's setup page. Never logged. |
| Entities | A `device_tracker` (home / not_home) per tracked person, keyed by their phone's MAC; a `binary_sensor.adult_home` (Jim, Stacy, Halmi); a sensor with the count of online clients; the full client list (name, MAC, IP, which Deco, since when) on a web UI page and in `lar presence`. |
| Polling | Every 30 s by default (the Deco doesn't push). Re-login on session expiry. A person goes `not_home` only after a grace period (default 10 min), because iPhones drop Wi-Fi while asleep. |
| Phones | Each tracked iPhone should use a fixed Private Wi-Fi Address on the home network (not "Rotating"), or its MAC changes. The setup page lists clients so Jim can pick each person's phone. |
| Automations that move to Lar | None required. HA's "adult is home" condition on Midnight tasks is disabled today; Lar's version can be switched on later. The home/away thermostat automation uses it in Phase 5. |
| Done when | Lar's presence matches reality once for each of Jim, Stacy and Halmi leaving and coming home, and the web UI shows who is in the house. Then keep an eye on it for a week for false "away". |
| To check early | Which Deco model and firmware Jim has, and whether its local login still works with the owner password (some firmware moved to TP-Link ID logins). If it doesn't, fall back to `presence_lan` (ARP/ping) for the same entities. Also whether Lar's login kicks HA's session or the Deco app's. |

### 4.5 Comfort (Phase 5)
| Automation | Devices | Plugin |
|---|---|---|
| Bedtime 19:30: lights to 1% (the Dyson steps are already native from Phase 2) | Hue | `hue` (local API with live event stream) |
| Home empty for 10 min: thermostat off, 3 lights off; someone home: thermostat to heat/cool | Nest (Google SDM API), Hue, Deco presence from Phase 4 | `nest_sdm`, `hue`, `deco` |
| Close the shade when the room drops below 68 °F, and 1 h before sunrise | Lutron Caseta (local TLS with client certs), Dyson temperature, sun position | `lutron_caseta`, `dyson`, core sun trigger |
| Fridge door open > 3 min → push | SmartThings | `smartthings` (official API) |
| Dryer at midnight, with its alert; Pushover as a second alert channel (built in Phase 1, not live) | LG ThinQ, Pushover | `lg_thinq` (plus LG's MQTT push, D5), `pushover`. Small enough to pull forward whenever Jim has the LG token. |
| All of the above visible in Apple Home | none | `lar-hap` HomeKit bridge |

### 4.6 Security, replacing Alarmo (Phase 8; waits on Project Z)
| Need | Today | Lar approach |
|---|---|---|
| 5 door contact sensors (Ring Alarm Contact Sensor gen 2, Z-Wave), intrusion and tamper | Z-Wave JS add-on | `zwave` plugin on **Project Z** (§7.1). Existing network keys are imported, so devices don't need re-pairing. |
| 2 water-leak/freeze sensors (Ring Flood & Freeze, Z-Wave) | same | same |
| Alarm panel: away mode has 60 s exit and entry delays; home mode is instant; siren runs 30 min; no codes | Alarmo (HACS) | Built-in `alarm` plugin: a persisted state machine, so an armed state survives restarts |
| Arm and disarm from phone or Siri | HA UI, and probably Apple Home through HASS Bridge | A Security System accessory on `lar-hap`, plus the web UI and CLI |
| Critical phone alert listing the open sensors | HA Companion app | `pushover`, emergency priority |
| Water leak: critical alert with a 15-min cooldown | automation | ported automation |
| Auto-disarm at 04:30 daily | automation | ported automation |
| Siren on HomePods: full volume, `intruder.mp3`, repeating "Intruder alert!" until disarmed | `apple_tv` (pyatv) + Piper TTS | `announcer` plugin on **Project A** (§7.2). Phase 8 ships with critical push only; the siren arrives with Phase 10. |
| "Washer/dryer/dishwasher has finished" announcements (08:00–19:00) | same | Phase 10 |
| Ring doorbell | Ring-MQTT add-on | Deferred. A native `ring` plugin later if wanted (unofficial API). |

**Not migrating unless asked:** Enphase, Roborock, Denon/HEOS, Harmony, Apple TV control, the LG TV, Google Calendar, Forecast.Solar, Pirate Weather, InfluxDB, Matter Server devices (inventory needed).

---

## 5. Architecture

```
          ┌───────────────────────── lar (one binary) ─────────────────────────┐
 YAML ───▶│ config + secrets ─▶ registry ─▶ state machine ◀─▶ event bus       │
          │                                    ▲   │            │            │
          │       automation engine ◀──────────┘   ▼            ▼            │
          │  (triggers · conditions · actions · minijinja)   store (state,  │
          │                                                   alarm, history)│
          │  plugins: home_connect · dyson · deco · hue · alarm · zwave…    │
          │     zwave ──▶ lar-zwave (Project Z)   announcer ──▶ lar-airplay  │
          │  api: REST + WebSocket · embedded web UI · CLI · lar-hap bridge  │
          └──────────────────────────────────────────────────────────────────┘
                     optional, community only: WASM plugins · out-of-process plugins
```

### 5.1 Core
- **Registry and state machine:** entities have ids, states and attributes. Every change goes on the event bus as a `tokio::sync::broadcast` event.
- **Actions (HA calls these services):** `domain.action` calls dispatched to plugins, the same shape as HA, so YAML ports over cleanly.
- **Supervisor:** each plugin runs in its own task, with health status, restart with exponential backoff, and panic isolation.
- **Store:** SQLite through `rusqlite` (bundled, WAL, `synchronous=FULL`), written from one dedicated thread. Phase 0 (X2) kept it over `redb`: redb saved only 0.5 MB of binary and 0.05 MB of memory, below the 1 MB bar for switching, and both survived 100 crash kills. It holds the state needed to restore after a restart and the alarm state. History and statistics (Phase 3, §4.3) live in a second SQLite file, `history.db`, written by the core crate `lar-history` with lighter durability settings; revision 8 dropped the earlier idea of an optional history plugin. **As built (D36):** all of history's timing lives in one async recorder task on the bus, driven by the `Clock`. It subscribes before plugins start, flushes every 30 s, packs at HH:01 and purges daily. A `lar-history` OS thread with its own SQLite connection runs each batch as one transaction and answers queries.
- **Platform layer:** installs as a launchd or systemd service from hand-written files (D9; Windows waits for Phase 6); handles directories and the log file, and later serial ports and mDNS.

### 5.2 Automation engine: a subset of HA's YAML
Supported from day one, because Jim's automations use all of it:
- **Triggers:** `time` (with `weekday`), `state` (`to`/`from`/`for`), `sun` (with offset), numeric threshold.
- **Conditions:** `state`, `template`, `time` (`after`/`before`), `or`/`and`/`not`, and `enabled: false` on any step.
- **Actions:** calling an action, `delay`, `wait_template` (`timeout`, `continue_on_timeout`, `wait.completed`), `repeat … until` (`repeat.index`), `if`/`then`/`else`, `parallel`, `stop`, `continue_on_error`.
- **Scripts** with `fields`. **Automation modes:** `single`/`restart`/`queued`/`parallel`.
- **Templates:** `minijinja` (a Rust version of Jinja2) with HA-style helpers: `states()`, `is_state()`, `state_attr()`, `now()`, `trigger.*`, plus filters such as `map`, `join` and `default`.
- **Device-based steps** (`device_id`/`entity_id` UUIDs) are translated into plain entity actions by the importer (§9), not supported at runtime.
- **Per-automation `run: shadow | live`** (§8). This is a separate key because HA already uses `mode` for `single`/`queued`. Shadow mode is still Phase 6.
- **Scoping (Phase 1, D12):** variables set inside a nested sequence (`if` branches, repeat bodies, parallel branches, `wait`) are not visible after it.
- **`now()` (Phase 1, D13)** renders as RFC 3339 (`2026-11-08T00:00:00-08:00`), not Python's format. Use `now().hour` and similar for parts.

### 5.3 Plugin tiers
1. **Built-in (all first-party plugins).** Rust crates compiled in behind cargo features. This is the fastest and smallest option. `lar build --with home_connect,hue` wraps cargo to produce a custom binary, like Caddy's `xcaddy`.
2. **WASM (optional feature, later).** Sandboxed, drop-in plugins in any language, for the community. It uses `wasmi`, a small interpreter, to protect the footprint. The interface is defined once in WIT.
3. **Out-of-process (optional, community only).** A documented JSON-RPC protocol for people who want to write plugins in other languages. First-party plugins never use it, and Jim's install never runs one.

We skip loading compiled plugin libraries at runtime. Rust has no stable binary interface between builds, so that approach would be fragile.

The trait as Phase 0 built it (`lar-plugin-api`; it changed from the first sketch: an added `run`, actions routed by `domain.name`, config passed unparsed, health pushed instead of polled):

```rust
#[async_trait]
pub trait Integration: Send + Sync + 'static {
    fn domain(&self) -> &'static str;                                   // "ntfy"
    fn config_schema(&self) -> schemars::Schema;                        // drives validation + UI forms
    /// Parse config; declare entities and actions. Must not wait on the network.
    async fn setup(&mut self, ctx: &Ctx, config: &PluginConfig) -> Result<Setup, PluginError>;
    /// Long-running work (event streams). Supervised: restarted with backoff on Err or panic.
    async fn run(&self, ctx: Ctx) -> Result<(), PluginError> { ctx.cancelled().await; Ok(()) }
    /// Handle an action declared in Setup; returns the action's response data.
    async fn call(&self, ctx: &Ctx, call: ActionCall) -> Result<serde_json::Value, PluginError>;
}
// PluginConfig { path, text, redact }: raw YAML text, so each plugin parses its own config
//   and errors carry file:line with secrets redacted.
// Ctx today: domain(), publish(state), set_health(), http(), now(), cancelled().
// Still to come as plugins need them: events(), store(), schedule(), mqtt(), serial().
```

Phase 1 additions (the real definition is in `crates/lar-plugin-api`, which supersedes this sketch):
- **D1:** actions aimed at entities (`switch.turn_on`, `select.select_option`, `button.press`) are routed by who owns the target entity. Untargeted actions such as `notify.ntfy` keep one owner.
- **D2:** `Ctx::add_entities` lets a plugin add entities while running. `Ctx::kv_get` / `kv_put` give each plugin a small key-value store, saved in SQLite's `kv` table.

The plugin API crate follows semver, with a stability promise from 1.0. Entity types to start with: `switch`, `binary_sensor`, `sensor`, `select`, `button`, `light`, `fan`, `climate`, `cover`, `lock`, `alarm_control_panel`, `media_player`, `notify`.

### 5.4 API, UI, HomeKit
- **API:** REST and WebSocket through `axum`, deliberately shaped like HA's (`/api/states`, `call_service`, `subscribe_events`) so existing tooling adapts easily. Phase 1 ships REST only; the WebSocket API moves to Phase 6 (D14). Phase 3 added three routes (D38):
  - `GET /api/history/period[/{start}]` in HA's shape: `filter_entity_id` is required, and at most 50,000 rows come back.
  - `GET /api/lar/statistics`: what HA's WebSocket `recorder/statistics_during_period` returns, for `5minute` and `hour`.
  - `GET /api/lar/history/status`.

  Numeric states come back as the shortest decimal. `lar history <entity> [--since] [--until] [--csv] [--stats]` uses these routes.
- **Web UI (view and configure):** server-rendered pages embedded in the binary, with no JavaScript framework and no build step. Phase 1 (D6) uses plain HTML forms with no JavaScript at all, and the templates are compiled in with `include_str!`; htmx and `rust-embed` are dropped for now. Pages are only rendered when opened, so the UI costs nothing while idle. The target binary cost is a few hundred KB, to be measured.
  - **View:** entities (each with a History section since Phase 3: an SVG chart, range links 1h/6h/24h/7d/30d/1y/all, Earlier and Later links, and a table of individual readings 100 per page), the status page (history file size, growth, write errors and gaps), automations (last run, step-by-step trace), plugin health, logs.
  - **Configure plugins:** forms generated from each plugin's `config_schema`, so there's no hand-written page per plugin, plus "Connect" buttons for sign-in flows such as Home Connect's.
  - **Credentials:** entered once, saved to the secrets file, never shown again.
  - **Automations:** turn on or off, "Run now", and edit with validation before saving. A visual automation editor comes at the public alpha.
  - **Access:** login required; reachable only on the home network by default. Phase 1 (D7): a password hashed with PBKDF2 from `ring`, kept in a session cookie. The CLI uses a random token that Lar writes to `<config dir>/api-token` (mode 0600).
- **Configuration files:** YAML stays the single source of truth, with one file per plugin and per automation (for example `config/plugins/home_connect.yaml` and `config/automations/midnight_tasks.yaml`).
  - Files the UI creates belong to the UI, and it rewrites them freely.
  - Files written by hand are only ever edited as raw text in the UI, so comments and formatting survive. Rewriting them through serde would drop comments.
  - There's no separate hidden UI store like HA's `.storage`.
- **`lar-hap` (HomeKit bridge):** our own HAP implementation built on RustCrypto (`srp`, `chacha20poly1305`, `ed25519-dalek`, `x25519-dalek`, `hkdf`), because the existing `hap` crate was last released in 2022. **Project A reuses its pairing and crypto code** (§7.2).

### 5.5 Repository layout
```
lar/
  crates/  lar-core  lar-config  lar-automation  lar-plugin-api  lar-api  lar-hap  lar-store  lar-history (recorder, codec, rules, charts, SQLite store, HA importer)  lar-platform (service files, log file)  lar (bin)
           lar-zwave  (Project Z, standalone-usable)   lar-airplay  (Project A, standalone-usable)
  plugins/ home_connect  lg_thinq  pushover  ntfy  dyson  deco  alarm  zwave  hue  lutron_caseta
           nest_sdm  smartthings  presence_lan  mqtt  homeassistant  announcer
  tools/   ha-import  zwave-cli  airplay-cli  mock-ntfy (test server)  mock-cloud (fake Home Connect, LG and Pushover servers for tests and CI)
  xtask/   size · idle · startup · cross · budgets (the CI footprint gate)
  bench/   BASELINE.md · results/
  docs/    (mdBook)
```

### 5.6 Library choices (checked on crates.io, 2026-11-07)
| Need | Crate | Status |
|---|---|---|
| async runtime | `tokio` | active |
| TLS | `rustls` (`ring` backend) | active. Platform verifier on macOS; `webpki-roots` on Linux, since the platform verifier fails without a CA bundle. |
| HTTP client | `reqwest` 0.13 (`rustls-no-provider` + `ring`, no default features) | active. Phase 0 choice. |
| YAML | `serde-saphyr` (`deserialize` only) | active. `serde_yaml` is deprecated and `serde_yml` is unmaintained. Handles tagged triggers and line numbers; `!secret` is a text pre-pass. |
| time, DST | `jiff` | active |
| templates | `minijinja` | active |
| MQTT client and embeddable broker | `rumqttc` / `rumqttd` | active. The broker can replace the Mosquitto add-on. The client arrives in Phase 2 (Dyson). |
| Deco local API crypto (Phase 4) | `rsa` 0.10, `aes`, `cbc`, `md-5` | active (RustCrypto). `rsa` 0.10 is patched for Marvin; see §4.4. |
| mDNS | `mdns-sd` | active |
| HTTP server | `axum` | active |
| storage | `rusqlite` (bundled, trimmed) | active. Phase 0 kept it over `redb` (X2). From Phase 3 it also holds history, with numeric readings packed into compressed hourly blocks instead of a separate time-series database (§4.3). |
| config schemas | `schemars` | active |
| embedded UI assets | `rust-embed` | active. Dropped for Phase 1 (D6): templates are compiled in with `include_str!`. |
| service install | hand-written launchd and systemd files | Phase 1 (D9) dropped the `service-manager` crate. On macOS, install also builds `~/Applications/Lar.app` so Local Network permission works (`docs/running-on-macos.md`). Windows waits for Phase 6. |
| sun position | NOAA equations, written in the sun-trigger chunk | Phase 1 (D10) dropped the `sunrise` crate, which pulls in `chrono`. The chunk slipped to Phase 5. |
| password hashing, HMAC | `ring` | direct dependency since Phase 1 (PBKDF2 for the UI login, D7) |
| async stream helpers | `futures-util` | direct dependency since Phase 1 |
| serial ports (Project Z) | `tokio-serial` / `serialport` | active |
| Z-Wave S0/S2 crypto (Project Z) | `aes`, `ccm`, `cmac`, `ctr`, `x25519-dalek` | active |
| HAP and AirPlay crypto | `srp`, `chacha20poly1305`, `ed25519-dalek`, `x25519-dalek`, `hkdf` | active |
| audio decoding (Project A) | `symphonia` | active |
| WASM (optional) | `wasmi` | active |
| Matter (research) | `rs-matter` | active, low adoption |

**Gaps confirmed:** the Rust Z-Wave crates on crates.io were last updated between 2016 and 2018 and are abandoned. The Rust AirPlay crates are almost all *receivers*; I found no maintained *sender* that can play to a HomePod. Both are open territory.

---

## 6. Roadmap

Each of Jim's phases is done when it **works once on its own**; after that we keep an eye on it over the following days. Sizes are relative (S/M/L/XL), not dates.

| Phase | Scope | Size | Exit criterion |
|---|---|---|---|
| **0. Spike** | Workspace, release profile, minimal state machine, scheduler, one HTTP plugin. Measure the real footprint on the M1 and a Pi. | S | Baseline numbers published; budgets in §3 confirmed or revised. **Done 2026-11-08 on the M1** ([`bench/BASELINE.md`](bench/BASELINE.md)). CI and its footprint gate run on `ten20j/lar`, and the gate was proven against a throwaway PR. Still owed: a run on a Pi. |
| **1. Midnight tasks on Lar** (**live 2026-11-08 with Home Connect only; exit run at 00:00 on 2026-11-09**) | The core (states, events, actions, scheduler, the automation engine from §5.2, storage, CLI, background service), plus `home_connect` (dishwasher), `lg_thinq` (dryer) and `pushover`. A small web UI: status page, "Run now", and setup pages for Home Connect, LG and Pushover. HA's "Midnight tasks" automation is turned off when Lar takes over, so the two never both act. **As built:** the dishwasher is live through `home_connect` with `ntfy` alerts; `lg_thinq` and `pushover` are built and tested against mocks, but their go-live moved to Phase 5. Jim accepted Phase 1 as built on 2026-11-08. HA keeps the dryer, and its "Midnight tasks" lost only the dishwasher steps. | L | Lar runs the midnight tasks **once, end to end, with no help from HA**, either triggered by hand with `lar run midnight_tasks` or at 00:00. Then keep an eye on the following nights: a short push after each run for the first week, then only on failure. |
| **2. Dyson: heaters off in the morning** (**live 2026-11-08**; plan: [phase-2-plan.md](phase-2-plan.md)) | `dyson` plugin over local MQTT with `rumqttc` (§4.2); setup page and import of HA's credentials; Wakeup 06:45 moves to Lar with a confirm-and-alert step, plus Bedtime's heater steps | M | Wakeup turns both heaters off once on Lar, with HA's copy off; then keep an eye on the following mornings |
| **3. History and statistics** (**done 2026-11-10**, live since 2026-11-09; plan: [phase-3-plan.md](phase-3-plan.md)) | `lar-history` (§4.3): a recorder on the event bus writing to its own `history.db`; compressed raw readings with per-sensor retention and recording rules; 5-minute and hourly min/mean/max, hourly kept forever; SVG charts on the entity page; an HA-shaped history API and `lar history`; optional import of HA's statistics | M | Both Dysons' entity pages show history recorded by Lar, from individual readings to the hourly band, and the footprint stays inside §3. **Met 2026-11-10**; Jim dropped the week of growth. |
| **4. Presence: who is home** (**next**; plan: [phase-4-plan.md](phase-4-plan.md)) | `deco` plugin over the Deco's local API (§4.4): per-person `device_tracker`s, `adult_home`, a "who's home" page in the web UI and `lar presence`; `presence_lan` only as a fallback | M | Presence matches reality for each adult leaving and returning once; the UI shows who is in the house |
| **5. Comfort + HomeKit** | `hue`, `lutron_caseta`, `nest_sdm`, `smartthings`, `lar-hap`; the rest of §4.5 moves over and HA's copies are turned off. Also the **LG ThinQ and Pushover go-live** from Phase 1 (the dryer moves from HA to Lar, with its alert) and LG's MQTT push (D5); this can be pulled forward on its own | L | Each automation runs once on Lar; devices, including the Dysons, show up in Apple Home |
| **6. Public alpha** | Docs site, installers, the full configuration UI (setup pages for every plugin, automation editing, a visual automation editor), `ha-import`, the `homeassistant` bridge and shadow mode (for people trying Lar next to their HA), HA-format MQTT discovery, ESPHome native API, footprint dashboard, plugin template, HA add-on package | L | Launch (§9) |
| **7. Project Z: native Z-Wave** | §7.1, milestones Z0–Z3 | XL | Jim's 7 Ring sensors report through `lar-zwave` with no Z-Wave JS running |
| **8. Security on Lar** | `alarm`, `zwave` plugin, critical alerts, Security System accessory, watchdog for sensors going quiet | L | One arm/trigger/disarm drill and one leak drill pass. **HAOS VM can now be shut down** (see §12, decision 4). |
| **9. Project A: native AirPlay sender** | §7.2, milestones A0–A3 | L/XL | Intruder clip plays on 3 HomePods at once and stops on disarm |
| **10. Announcements** | `announcer` plugin: alarm siren, "has finished" announcements | S | One siren drill passes |
| **Later** | Project Z milestone Z4, WASM tier, Matter research, a native `ring` plugin | n/a | n/a |

---

## 7. Future native projects

Both are built as **standalone crates with their own CLI**, usable without Lar. That makes them useful to the wider Rust community, which is one of the strongest levers for contributors and popularity (§9). Lar's `zwave` and `announcer` plugins are thin adapters on top.

### 7.1 Project Z: `lar-zwave`, a native Rust Z-Wave controller driver

**What it replaces:** Z-Wave JS, the Node.js driver used by HA's add-on. **Target:** the same coverage Jim needs, in a few MB.

**Hardware:** Jim's Silicon Labs 700/800-series USB stick, which talks the Z-Wave **Serial API** over USB serial. The stick runs the radio protocol itself; the host driver handles everything above it.

**Layers to build, bottom-up:**
1. **Serial API framing:** start-of-frame, length, request/response type, function ID, payload, checksum; ACK/NAK/CAN handling, timeouts and retransmits.
2. **Controller commands:** init data, capabilities, home and node IDs, send data, incoming application commands and node-info updates, add/remove node, soft reset, RF region. Long Range (16-bit node IDs) for 800-series sticks.
3. **Encapsulation:** Multi Channel, CRC-16, Supervision, Transport Service (segmentation), **Security S0** (AES-128) and **Security S2** (Curve25519 key exchange, AES-CCM, CMAC-based key derivation, nonce management). S2 is the hardest single piece.
4. **Node interview:** node info → Version, Manufacturer Specific, Z-Wave Plus Info, Association and Multi Channel Association (lifeline to the controller), Wake Up (battery sleep cycles), Battery, Configuration.
5. **Command classes, sensors first:** Notification (Home Security intrusion and tamper; Water Alarm leak; Heat Alarm underheat), Binary Sensor, Basic, Battery, Wake Up, Device Reset Locally. Locks, switches, dimmers and thermostats come later.
6. **Network management:** inclusion/exclusion with S2 bootstrapping (DSK PIN) and SmartStart (QR code), failed-node handling, route rebuilds, controller memory (NVM) backup and restore. Firmware OTA is optional.
7. **Device metadata:** reuse the Z-Wave JS device configuration database (MIT-licensed JSON) for parameter definitions, with attribution. Confirm the license before importing.

**Migration of Jim's existing network:** import the S0/S2 network keys from the Z-Wave JS add-on config, plus each node's granted security class from Z-Wave JS's cache. Devices then keep working without re-pairing.

**Milestones:**
| | Scope | Exit |
|---|---|---|
| Z0 | Framing, controller init, node list (unencrypted) | Lists the controller and all 7 Ring sensors |
| Z1 | Decrypt S0/S2 reports with imported keys; Notification, Battery, Wake Up | Door open/close and leak-test events reach Lar within 1 s, matching Z-Wave JS logs |
| Z2 | Outgoing S2 commands, Supervision, lifeline checks, Configuration | Re-interview every node; change one sensor parameter |
| Z3 | Inclusion/exclusion with S2 bootstrapping and SmartStart; NVM backup | Exclude and re-include one sensor end to end |
| Z4 (later) | Route rebuilds, Long Range, OTA, more command classes (locks, switches, thermostats) | Community-driven |

**Testing:**
- **Golden tests from real traffic.** While Z-Wave JS still runs, capture its debug serial logs from Jim's network and use them as replay tests.
- **A mock controller** for CI.
- **A second USB stick and one or two cheap test sensors** (recommended), so development never disrupts the live alarm.

**References:** the public Z-Wave specifications (Z-Wave Alliance), and Z-Wave JS's source code and documentation as the reference implementation (MIT).

### 7.2 Project A: `lar-airplay`, a native Rust AirPlay *sender* for HomePods

**What it replaces:** pyatv's audio streaming, which HA uses today for the siren and announcements.

**Scope:** short announcements, not a music player. That means playing a clip to one or more HomePods, setting volume, looping until told to stop, and stopping.

**Layers to build:**
1. **Discovery** with `mdns-sd`: `_airplay._tcp` / `_raop._tcp`, parsing the capability flags and device keys from TXT records. Jim's network already shows Kitchen, Living Room, Master, Master Bath and TV.
2. **Pairing:** HomePods require a HAP-style pairing handshake before streaming. pyatv documents a "transient" pairing for HomePods that stores no keys. This **reuses `lar-hap`'s SRP, Ed25519, X25519, HKDF and ChaCha20 code**, which is the main synergy between the two projects.
3. **Control channel:** RTSP session setup, volume, flush and teardown, encrypted after pairing.
4. **Audio path:** RTP packets over UDP with the AirPlay timing channel. Audio is sent as ALAC, and *uncompressed* ALAC frames avoid writing a real encoder. Input comes from WAV/FLAC/MP3 decoded with `symphonia`.
5. **Playback:** to several HomePods at once (alarm use doesn't need sample-accurate sync), loop until stopped, recover from a busy or asleep speaker.
6. **Speech without a runtime TTS engine:** announcement text is rendered to audio once, at config time, and cached. Templated messages like "{device} has finished" are expanded per device. A native runtime TTS (for example Piper through ONNX) stays an optional feature because of its size.

**Milestones:**
| | Scope | Exit |
|---|---|---|
| A0 | Discovery and capability parsing | Lists Jim's HomePods with their features |
| A1 | Transient pairing and an encrypted RTSP session | Authenticated session with the Kitchen HomePod |
| A2 | RTP audio of a WAV clip, plus volume | `intruder.mp3` plays on one HomePod |
| A3 | Multiple targets, loop and stop, error recovery | Alarm drill on 3 HomePods; stops on disarm |
| A4 (later) | AirPlay 2 buffered-audio mode if HomePods require it for reliability; Apple TV targets; runtime TTS | n/a |

**Prerequisite to check on the HomePods:** the Home app's "Allow Speaker & TV Access" setting must let local devices stream.

**References and licensing:**
- pyatv's documentation and source (MIT).
- The Rust AirPlay *receivers* on crates.io (`shairplay`, `openairplay2`, `rust-airplay`), for protocol details. Check each license first.
- **Never copy GPL code** (for example OwnTone) into this MIT/Apache project.

**Risk:** AirPlay is reverse-engineered. An Apple firmware update can change behavior. Keep a HomePod firmware compatibility matrix, plus a nightly self-test that plays a silent clip.

---

## 8. Reliability (it's a security system)

- **Simple rollout.** Each automation moves to Lar by running it once on its own, then keeping an eye on it. HA's copy is turned off at the same moment, so the two never both act. For the first week after a move, Lar sends a short push after each run; after that it only speaks up on failure.
- **Shadow mode (optional, Phase 6).** For other people trying Lar next to their HA, an automation can run as `shadow` and log what it would do. Jim's rollout skips it.
- **Self-monitoring.** If an entity is `unavailable` beyond a threshold, a plugin is unhealthy, or a scheduled run is missed, Lar sends a high-priority alert. Today's Z-Wave outage would have produced one.
- **Missed triggers.** If Lar was down at 00:00, a configurable catch-up window (default 30 min) runs the task late instead of skipping it.
- **Durability.** Alarm state and entity state are persisted on every change and restored on startup. Shutdown on SIGTERM is graceful. History is written in batches and may lose its last ~30 s in a power cut, by design (§4.3).
- **Testing:**
  - a fake clock covering DST and midnight edge cases
  - recorded HTTP fixtures for Home Connect and ThinQ
  - Z-Wave serial replays and an AirPlay session mock
  - property tests on the alarm state machine
  - the midnight automation as a golden test

---

## 9. Popularity strategy

1. **Zero-risk trial next to HA.** Ship as an HA add-on and as a standalone binary. `lar import --from http://homeassistant.local:8123` pulls in entities and automations and translates the device-based steps. Shadow mode then shows what Lar would do before you trust it.
2. **Broad device coverage without 2,000 integrations:**
   - **HA-format MQTT discovery**, so Zigbee2MQTT, ESPHome (MQTT mode), Tasmota and other devices that already announce themselves to HA work on day one
   - an **ESPHome native API** plugin
   - the **HomeKit bridge**
   - the **HA bridge**
3. **Footprint as the headline.** Publish reproducible benchmarks against HAOS, HA Core, openHAB and Homebridge, with CI-enforced budgets and an official "runs on a Pi Zero 2 W" claim.
4. **Flagship crates that fill real Rust gaps:** `lar-zwave` (no live Rust Z-Wave driver exists), `lar-airplay` (no maintained Rust AirPlay sender) and `lar-hap` (the HomeKit crate was last released in 2022). Each gets its own README and CLI and is usable without Lar. They draw contributors from outside home automation too.
5. **Easy installs:** Homebrew, `cargo install`, static Linux builds, a Docker image built `FROM scratch`, a Pi guide and a one-line installer.
6. **Plugin developer experience:**
   - a `cargo-generate` template and a "write a plugin in 30 minutes" tutorial
   - a plugin index
   - ports prioritized by HA's public integration-usage analytics
7. **Community setup:**
   - MIT/Apache-2.0 dual license
   - CONTRIBUTING guide, good-first-issue ports, a Matrix or Discord channel
   - an RFC process for changes to the core API
8. **Launch** after Phase 6: Show HN, r/rust, r/homeassistant, r/homeautomation, with a demo comparing RAM side by side. A second launch moment comes when Project Z lands ("native Rust Z-Wave").
9. **Trademark care:** no "Home Assistant" in the name or logo. Describe compatibility factually, and check the Open Home Foundation's trademark guidelines.

---

## 10. Risks

| Risk | Mitigation |
|---|---|
| Footprint creep | Per-PR CI budgets; plugins are features |
| History grows faster than expected as sensors are added | Recording rules and per-sensor retention, compressed numeric blocks, size and growth on the status page; an export plugin to an external time-series database if a house outgrows SQLite (§4.3) |
| Home Connect connection flakiness or rate limits | Event stream plus cached state, reconnect with backoff, minimal polling |
| **Project Z: S2 security is complex, and bugs mean missed alarms** | Replay tests from real traffic, a spare test stick, a drill on the real sensors before cutover, sensors-only scope first |
| **Project A: AirPlay is reverse-engineered and can break on Apple updates** | Announcement-only scope, a compatibility matrix, a nightly self-test, and critical push as the primary alarm channel |
| Security on Lar waits for Project Z | HA keeps running for the alarm until Phase 8 (§12, decision 4) |
| Licensing contamination | MIT/Apache only; no GPL code; reuse the Z-Wave JS device database only after a license check |
| Deco firmware changes its local login or encryption | Pin tested firmware versions in the plugin docs; `presence_lan` (ARP/ping) as a fallback feeding the same entities |
| Unofficial cloud APIs (Ring, Schlage) break | Kept as optional plugins, not core |
| Scope creep toward "rewrite all of HA" | Non-goals in §1; coverage through MQTT, ESPHome, HomeKit and the HA bridge |
| One-maintainer bus factor | Public from Phase 6; flagship crates; contributor documentation |

---

## 11. What Jim needs to provide (I can't create accounts or enter credentials)
- A Home Connect developer account and app (free), for the `home_connect` client ID and secret (Phase 1, done).
- The ntfy iPhone app, subscribed to the random topic name kept in `secrets.yaml` (Phase 1).
- Nothing new for Dyson (Phase 2): the local credentials come from HA's existing config. Jim's go-ahead to turn off HA's Wakeup automation (and Bedtime's heater steps) when Lar takes over.
- Nothing for history (Phase 3). For the upgrade, Jim re-accepted the Xcode license and allowed the new `lar` binary under macOS Local Network privacy. Since 2026-11-11 the service runs from `~/Applications/Lar.app`, so the permission survives upgrades (`docs/running-on-macos.md`). Still optional: a copy of HA's `home-assistant_v2.db` from the VM, to import HA's long-term statistics.
- For Deco presence (Phase 4): the Deco model and firmware version, the owner password (typed into Lar's setup page, or imported if HA's Deco integration has it), each adult's phone picked from the client list, and those phones set to a fixed Private Wi-Fi Address.
- An LG ThinQ personal access token (LG ThinQ Developer site) (now Phase 5).
- A Pushover account and app token, with Critical Alerts turned on in the iOS app (now Phase 5).
- Z-Wave network keys and the node cache exported from the Z-Wave JS add-on (Project Z).
- Optional but recommended for Project Z: a spare 800-series Z-Wave USB stick and one or two test sensors.

## 12. Open decisions
1. **Name.** "Lar" is free on crates.io. Other free names: *Eave*, *Inglenook*, *Hob*, *Hearthd*. Check GitHub, domains and trademarks before choosing.
2. **License.** MIT/Apache-2.0 dual is recommended.
3. **Repository.** Public from day one, or private until Phase 6? Which GitHub owner or org?
4. **Security until Phase 8.** Keep HA running just for the alarm and leak sensors until native Z-Wave lands (recommended), or shut the VM down after Phase 5 and go without the alarm in the meantime?
5. **Platforms for v1.** macOS and Linux (including the Pi) recommended first, Windows at the public alpha.

## 13. References
- Live config read from HA 2026.9.4 (automations, scripts, Alarmo config, device registry) on 2026-11-07
- Pushover iOS Critical Alerts: https://blog.pushover.net/posts/2020/2/ios-critical-alerts
- HA Home Connect integration: https://www.home-assistant.io/integrations/home_connect/
- HA LG ThinQ integration and official SDK: https://home-assistant.io/integrations/lg_thinq, https://github.com/thinq-connect/pythinqconnect
- HA deprecation of Core installs: https://home-assistant.io/blog/2025/05/22/deprecating-core-and-supervised-installation-methods-and-32-bit-systems/
- Crate status from crates.io API, 2026-11-07
