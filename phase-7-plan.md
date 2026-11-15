# Lar Phase 7: implementation plan (security: the alarm)

*Companion to [rust-home-hub-plan.md](rust-home-hub-plan.md) (revision 10, "the main plan") and the Phase 1–6 plans, whose code this builds on. Covers main plan §4.6 ("Security, replacing Alarmo"), moved forward from Phase 9 to Phase 7 at Jim's request. Drafted 2026-11-13; revision 2 on 2026-11-14 applies Jim's answers to the three scope questions, and revision 3 the same day applies his L0 answers (D114). The work is cut into small, parallel chunks, and a Sonnet subagent can finish each one on its own. Status: waves 1–4 merged on 2026-11-14 (all eight cards); wave 5 with Jim is next. See §15.*

---

## 1. What Phase 7 delivers

Jim, 2026-11-13: *"Please plan for the next phase. I want to build the security system plugin."*

In one line: Lar gets its own burglar alarm. It watches the five door sensors. On most nights it arms itself in home mode at midnight and disarms at 04:00. It has an away mode with exit and entry delays for arming by hand from the web page. When it goes off, the HomePods play the siren and the phones get an ntfy push.

**Why now:**
- Since the HA VM went down (2026-11-09/10), **nothing in the house is armed**. The door sensors report to Lar (Phase 5) and the HomePods can play the siren (Phase 6), but nothing connects a door opening at night to the siren.
- Every piece it needs is live: the sensors, the siren scripts, ntfy and presence. The alarm is mostly new logic, not new hardware.

**Jim's answers to the three scope questions (2026-11-14), which size this phase (D95):**
1. *"I am fine with just arming from web page. But most of the time I'd like autoarm at 12am and disarm at 4am."* Arming by hand is the web page (plus the CLI, which the tests and drills use). There is no Apple Home in this phase; the HomeKit bridge moves to Phase 8 (D94). A switch on the web page turns the midnight auto-arm off for the nights Jim doesn't want it (D106).
2. *"Use ntfy notification only. And obviously the homepod alert sirens."* No Pushover (D109).
3. *"When nobody is home, do not autoarm."* At midnight, if nobody is home, the alarm stays off and a push says so (D107). When everyone leaves, Lar only sends a reminder; it never arms away by itself.

**Jim's answers to the L0 questions (2026-11-14), which settle the config (D114):**
1. Late arrivals: *"No need for 30s delay. Just trigger."* Home mode has no entry delay on any door.
2. Which doors: *"Everything."* All five doors are watched in away and home mode, with their tamper switches.
3. Leaks: *"No siren for leaks, the flood sensors should not be part of the security system."* The leak and freeze sensors stay out of the alarm, and the leak push stays as it is.
4. Silent pushes at night: *"No worries. The siren is the main thing we need."* No phone settings are part of this phase.
5. The drill: *"Let's do the drill after everything is implemented in this phase."* The siren drills wait until every card is merged and the alarm is live (wave 5). Jim picks the time and the volume then.

### 1.1 What "done" means

- `alarm_control_panel.security` exists, with Home Assistant's states: `disarmed`, `arming`, `armed_home`, `armed_away`, `pending`, `triggered`. `switch.security_auto_arm` exists and is on.
- **Midnight works:** at 00:00, with someone home and the switch on, the alarm arms in home mode and a quiet push says so. With nobody home it stays off, and a push says why. With the switch off it stays off, and a quiet push says so. At 04:00 home mode is disarmed; away mode is never touched. E's end-to-end test covers every path; live, one real night is checked.
- **The full drill passes once, with Jim:** he arms away from the web page on his phone; the 60 s exit delay runs; the front door opens; a push says "disarm within 60 s"; 60 s later the siren plays on all four HomePods and an ntfy priority-5 push names the door; disarming on the web page silences every HomePod within 3 s.
- Home mode triggers at once when a door opens. A tamper (sensor cover removed) triggers in any armed state.
- A door left open when the alarm arms (for example a garage door at midnight) is skipped until it closes, and the push says so (D100).
- **Restarts are safe:** a restart during the exit delay keeps the same deadline; a restart while triggered keeps the alarm triggered and the siren starts again; a restart never disarms. **A restart doesn't log the phones out of the web page** (D110).
- The web page has Arm home, Arm away, Disarm and the auto-arm switch, and works well on a phone. `lar alarm` does the same from the CLI.
- Lar's footprint is measured and stays under main plan §3's 20 MB idle ceiling, or Jim decides.
- **No week-long watching** (Jim's rule since Phase 3). The phase closes once the one-time checks in §12 pass.

### 1.2 Decisions this plan makes

Numbering continues from the Phase 6 plan's D77–D93. Wave 5 writes them back into the main plan.

| # | Decision | Why |
|---|---|---|
| D94 | **Roadmap.** Security moves from Phase 9 to Phase 7. Comfort (Hue, Lutron, Nest, SmartThings, the LG ThinQ go-live) with the whole HomeKit bridge becomes Phase 8, the public alpha Phase 9. Announcements stay Phase 10. The HomeKit design drafted for this phase on 2026-11-13 is kept in [phase-8-homekit-draft.md](phase-8-homekit-draft.md) for Phase 8. | Jim's call (2026-11-13), and his choice of web-only arming (2026-11-14). Nothing in the house is armed today. |
| D95 | **Jim's three answers** (§1): arming by hand from the web page (and the CLI); ntfy and the HomePod siren, no Pushover; home mode armed automatically at 00:00 and disarmed at 04:00 on most nights, never when nobody is home. | Jim, 2026-11-14. |
| D96 | **Plugins may read and watch** (main plan §5.3, "still to come: events()"). `Ctx` gains `state(entity_id)` and `subscribe()` (the event bus). Default trait methods keep every other `CtxBackend` compiling. `Ctx::call` waits for Phase 8, which needs it for HomeKit. | The alarm must see the Z-Wave plugin's door entities. |
| D97 | **The alarm is a panel; its reactions are YAML.** The `alarm` plugin owns the states, the delays, the sensor watching, persistence and the auto-arm switch. It never calls an action. The siren, the pushes, stopping the siren, the midnight auto-arm and the 04:00 auto-disarm are shipped automations (§5.8). A new trigger, `trigger: homeassistant` with `event: start` (HA's own syntax; `trigger: lar` is an alias), lets the siren start again after a restart while triggered. | This is Home Assistant's own model (`alarm_control_panel` plus automations). Jim already edits pushes in YAML (he rewrote the leak push). The automation engine is Lar's most-tested part, and the end-to-end test runs the shipped files. |
| D98 | **The panel speaks Home Assistant.** One entity, `alarm_control_panel.<slug of name>` (`security`). States: `disarmed`, `arming` (exit delay), `armed_home`, `armed_away`, `armed_night`, `pending` (entry delay), `triggered`. Entity actions: `alarm_control_panel.alarm_arm_home`, `alarm_arm_away`, `alarm_arm_night`, `alarm_disarm`, `alarm_trigger`, with data `force` (bool), `changed_by` (text) and `code` (accepted and ignored). Attributes in §5.5. | HA-style YAML and tools port over unchanged (main plan §5.2). |
| D99 | **Modes, delays and sensors.** Modes `home`, `away` and optional `night`, each with `exit_delay_secs` and `entry_delay_secs` (Alarmo's shape). Jim's config: away 60/60, home 0/0, no night, every door in both modes, none `instant`, every tamper watched (D114). Each sensor names the modes that watch it (default all) and may be `instant` (no entry delay), and names its tamper entity. `trigger_mins` (default 30) is how long `triggered` lasts. | Matches HA's Alarmo setup: away has 60 s delays, home is instant, the siren runs 30 minutes (main plan §4.6). |
| D100 | **A door open at arming is skipped until it closes** (what alarm panels call force arming). When the panel becomes armed (at the end of the exit delay, or at once when there is none), each watched door that is open is *bypassed*. It is watched again as soon as it closes. The bypassed doors are an attribute, and an automation pushes "Armed home, but Garage front door is open and not watched". With `open_sensors: refuse`, arming fails instead, with the open doors named; `force: true` overrides that. | The midnight auto-arm has nobody to ask. Skipping one open door still protects the rest of the house, the push tells someone to close it, and once it is closed it is protected too. |
| D101 | **What triggers.** While armed, a watched door going from closed (or unavailable) to open starts the entry delay (`pending`), or triggers at once when the mode has no entry delay or the sensor is `instant`. During `pending`, more doors change nothing, except an `instant` one, which triggers. A tamper `on` triggers at once in `arming`, any armed state and `pending`. Doors are ignored during `arming`. `alarm_trigger` triggers from any state (a panic button). After `trigger_mins`, the panel goes back to the armed mode it was in (doors still open are bypassed, D100); a panic from `disarmed` goes back to `disarmed`. | Alarmo's and HA's manual alarm's behaviour, plus tamper as alarm panels treat it. Going back to armed after 30 minutes keeps the house protected if nobody disarms. |
| D102 | **A quiet sensor never triggers.** A watched door that is `unavailable`, `unknown` or missing is listed in the `unavailable_sensors` attribute, and the plugin's health turns `Degraded` and names it. An automation pushes when this happens while armed. A sensor entity that doesn't exist at all (a typo) is treated the same way. | A dead battery must not sound the siren at 3 AM, but it must not go unnoticed either. |
| D103 | **Commands.** Arming works from `disarmed` and from another armed mode (the new mode's exit delay runs); arming the mode already set is a success that changes nothing. Arming during `pending` or `triggered` is refused ("disarm first"). Disarming works from every state. **No codes**, as with Alarmo today: the web page needs a login and the API a token. `changed_by` records who acted: "web UI", "lar CLI", "auto-arm", "auto-disarm". | Simple rules, and the history shows who armed or disarmed. |
| D104 | **Persistence and restarts.** The whole machine (state, mode, deadline, bypassed doors, who triggered it) is saved in the plugin's `kv` on every change and restored before the first publish. Deadlines are wall-clock times. On start: an exit delay that ended while Lar was down → armed (with D100's check); an entry delay that ended less than `trigger_mins` ago → `triggered`, and the trigger time counts from the old deadline; an entry delay that ended longer ago → armed, with `last_event: missed_entry` (a push says so); a trigger time that ended → armed. **A restart never disarms.** | An armed state must survive restarts (main plan §4.6). Sounding a siren hours late helps nobody, but a short outage must not swallow an alarm. |
| D105 | **The state machine is pure.** `machine.rs` has no clock, no I/O and no tokio: `step(config, view, input, now)` changes the machine and says whether anything changed. The plugin wraps it with timers, events and publishing. It is tested with exact cases and with 10,000 random input sequences checked against nine invariants (§7, MA), using a seeded generator written in the test (no `proptest` crate). | Main plan §8 asks for property tests on the alarm state machine. Pure logic is where exact tests are cheapest. |
| D106 | **The auto-arm switch.** The alarm plugin also owns `switch.<panel slug>_auto_arm` (`switch.security_auto_arm`, "Security auto-arm"). It is `on` at first start and kept in `kv`. It is turned off and on from the alarm page, `lar alarm auto-arm off`, or `switch.turn_off`/`turn_on`. It only stores the choice; the midnight automation reads it. While it is off, a quiet push at midnight says the alarm stays off. | Jim wants auto-arm "most of the time". Some nights (a guest, someone coming home late) he will want to skip it, and a switch on the page is quicker than editing YAML. The nightly push keeps the switch from being forgotten. |
| D107 | **Midnight and 04:00** (shipped automations, §5.8). At 00:00, only if the panel is `disarmed`: the switch is off → a quiet push, no arm; `binary_sensor.adult_home` is `off` → a push, no arm; otherwise `alarm_arm_home` with `changed_by: auto-arm`. If presence is `unknown` or `unavailable` (the Deco is down), it arms: the alarm fails toward protecting the house. At 04:00, only from `armed_home` or `armed_night`: `alarm_disarm` with `changed_by: auto-disarm`. Never from `armed_away`, `pending` or `triggered`. | Jim's schedule and his rule "When nobody is home, do not autoarm". All three of Jim, Stacy and Halmi count for `adult_home` in `deco.yaml`, so it means "anyone home". Never disarming away keeps the house armed on a trip; never disarming `triggered` keeps a real alarm going. |
| D108 | **The alarm's other automations** (§5.8): the siren and the priority-5 push on `triggered`; the "disarm within 60 s" push on `pending`; stopping the siren on `disarmed` or when the trigger time ends; a push on arming (louder when a door is bypassed); pushes for a failed arm and for sensors going quiet while armed; a reminder push when nobody is home and the alarm is off (it never arms). | Jim's HA setup, minus the critical alert. |
| D109 | **ntfy is the only push.** Break-in: priority 5. Entry delay, bypassed door, failed arm, quiet sensor: priority 4. Nobody home at midnight: 3. Armed, auto-arm off: 2. ntfy's iPhone app can't send Critical Alerts, so its pushes may arrive silently in silent mode or a Focus. Jim accepts this (D114): the HomePod siren is the alarm inside the house, and the push matters most when nobody is home. Pushover stays built but not live. | Jim's choice (2026-11-14). |
| D110 | **Web sessions survive restarts.** Today sessions live only in memory (`crates/lar-api/src/auth.rs`), so every Lar restart logs every phone out, and a session ends after 30 days even when used daily. With the web page as the only phone control, a logged-out phone can't disarm within the 60 s entry delay. Sessions move into the `kv` that `Auth` already holds, with each id stored only as its SHA-256 digest. They last 90 days, and a session used with less than 45 days left is renewed to 90 (with a fresh cookie). At most 32 sessions; the oldest goes first. | Found while planning (2026-11-14). `lar.db` is mode 0644, so it must never hold a usable session id. |
| D111 | **Web UI and CLI.** `/ui/alarm`, built for a phone: the state in large text, the delay's end time, the open, bypassed and unavailable doors, a large Disarm button at the top whenever the alarm isn't `disarmed`, a button per mode, a "force" checkbox only when the policy is `refuse`, and the auto-arm switch. The page reloads itself every 5 s during `arming`, `pending` and `triggered` (a `<meta refresh>`, still no JavaScript, D6). The status page gets an alarm line. CLI: `lar alarm [status \| arm <mode> [--force] \| disarm \| trigger --yes \| auto-arm <on\|off>]`. | The web page is how the family arms and disarms by hand. The live API listens on 0.0.0.0:8124, so any phone on home Wi-Fi reaches it. |
| D112 | **No agent arms the real alarm or makes a sound.** Tests use `FakeBackend`, `mock-zwave`, `mock-ntfy`, `mock-deco` and `mock-airplay`. The live service isn't restarted before wave 5. Wave 5 runs with Jim. | Phase 6's D93: a siren or a surprise "Security armed" push at night would not be welcome. |
| D113 | **Crates and footprint.** No new external crates. New: `plugins/alarm` (`lar-plugin-alarm`). `lar-plugin-api` gains `tokio` (`sync`). **Size target: at most 100 KB** of release binary; idle memory under 0.2 MB. The live idle peak was 17.84 MB against the 20 MB ceiling (2026-11-13). If the size grows past the 3 % ratchet or the live peak goes over 20 MB, stop and decide with Jim. | Same rules as Phases 4–6. Only 2.2 MB of memory headroom is left (main plan §3). |
| D114 | **Jim's L0 answers** (§1). Home mode is instant on every door, with no entry delay for late arrivals: anyone coming home after midnight disarms on the web page before opening a door, or turns auto-arm off for that night. Every door is watched in both modes, with its tamper. The leak and freeze sensors are not part of the alarm, and leaks never sound the siren. No phone settings for ntfy. The siren drills run in wave 5, after every card is merged and the alarm is live, at a time and volume Jim picks then. The 04:00 rule (D107) stands; Jim asked for no change. | Jim, 2026-11-14. |

### 1.3 Out of scope

Apple Home and Siri (Phase 8; see [phase-8-homekit-draft.md](phase-8-homekit-draft.md)), `Ctx::call` and `lar.db` mode 0600 (both go with HomeKit to Phase 8), Pushover, codes and PINs, vacation and custom-bypass modes, zones and rooms, a keypad, sirens other than the HomePods, arming away or disarming by presence, cameras, the Ring doorbell, professional monitoring, SMS, an entry delay in home mode, and the leak and freeze sensors, which never sound the siren (D114).

---

## 2. Findings (2026-11-13 and 14)

### 2.1 The house today

| Sensor | Entities (Phase 5, `plugins/zwave.yaml`) | In the alarm (Jim confirmed, D114) |
|---|---|---|
| Front door (node 14) | `binary_sensor.front_door`, `_tamper`, `sensor.front_door_battery` | away and home, entry delay in away |
| Garage side door (10) | `binary_sensor.garage_side_door`, `_tamper`, `_battery` | away and home |
| Garage front door (11) | `binary_sensor.garage_front_door`, `_tamper`, `_battery` | away and home |
| Master sliding door (15) | `binary_sensor.master_sliding_door`, `_tamper`, `_battery` | away and home |
| Family sliding door (16) | `binary_sensor.family_sliding_door`, `_tamper`, `_battery` | away and home |
| Kitchen sink (12), Water heater (13) | `binary_sensor.<name>_leak`, `_freeze`, `_tamper`, `sensor.<name>_battery` | not part of the alarm (D114); the leak push has been live since Phase 5 |

- A door's state is `on` when open and `off` when closed; `device_class` is `door`. Entities go `unavailable` after 25 h of silence, or all at once when the stick is gone (Phase 5, D71). The kitchen window sensor seemed dead and isn't paired.
- **HA's alarm (Alarmo), from the main plan §4.6 (read from HA on 2026-11-07):** away mode with 60 s exit and entry delays, home mode instant, the siren for 30 minutes, no codes, an auto-disarm at 04:30 (Jim now wants 04:00), and a critical phone alert listing the open sensors. Which doors each mode watched was not written down, and the HA VM is down. Jim's answer: every door in both modes (D114).
- **The siren is ready:** `scripts/homepod_siren.yaml` (the intruder clip on all four HomePods, volume 1.0, looping, at most 30 minutes) and `scripts/homepod_siren_stop.yaml` are live. Jim heard the siren on all four HomePods on 2026-11-13.
- **Presence is live:** Jim, Stacy and Halmi are tracked by the Deco plugin. All three count as adults in `deco.yaml`, so `binary_sensor.adult_home` is `on` when any of them is home (Phase 4, D51).
- **ntfy is live** (Phase 1): `notify.ntfy` takes `title`, `message`, `priority` (1–5) and `tags`. It has no click link.
- **The web login:** sessions are kept in memory with a fixed 30-day life (`crates/lar-api/src/auth.rs`, `SESSION_TTL`, `create_session`). A restart logs every phone out. D110 fixes this.
- The live API listens on `0.0.0.0:8124`, so a phone on home Wi-Fi can reach the web UI. `base.html` already has a viewport tag for phones.
- `midnight_tasks.yaml` (dishwasher and dryer) also runs at 00:00; the two don't touch each other.

### 2.2 What the code offers, and what it lacks

- A plugin is an `Integration` (`crates/lar-plugin-api/src/integration.rs`). **Its `Ctx` can only publish its own entities** (`ctx.rs`): there's no way to read another plugin's state or watch the bus. D96 adds both.
- `CoreBackend` (`crates/lar-core/src/backend.rs`) holds the `StateMachine` and the `Bus`, so `state` and `subscribe` are a few lines each.
- The supervisor runs every plugin's `setup` before any `run`, and states are restored from `lar.db` before that. A plugin that subscribes in `setup` misses no change.
- The bus is a `tokio::sync::broadcast` of 1,024 events; a slow subscriber gets `Lagged` and must re-read states.
- A plugin may own entities in several domains and handle their entity actions; Dyson and Home Connect already handle `switch.turn_on`/`turn_off` (`plugins/dyson/src/lib.rs`).
- The automation engine's triggers are `time`, `state` (with `attribute`, `from`, `to`, `for`), `numeric_state` and `sun` (`crates/lar-config/src/model.rs`, `crates/lar-automation/src/trigger/`). There is no start trigger (D97 adds one). Only `lar-config` and `lar-automation` match on `Trigger`. Conditions (`state`, `numeric_state`, `template`, `time`, `and`, `or`, `not`) and the `if` and `stop` steps already exist, so the midnight rules are plain YAML. A time trigger's `at` takes a list of times.
- The web UI is server-rendered with `minijinja` templates compiled in (`crates/lar-api/src/ui/`); `presence.rs` is the closest model for a new page. The CLI's subcommands are in `crates/lar/src/cli.rs` and talk to the API.
- `crates/lar/tests/zwave_e2e.rs` drives door events through `mock-zwave` with in-process `SimNode`s and the shipped YAML: the model for the alarm's end-to-end test. `crates/lar/tests/deco_e2e.rs` moves people home and away with `mock-deco` (`set_clients`; the Deco plugin accepts `poll_interval_secs: 1` and `consider_home_secs: 0`).

### 2.3 Phase 1–6 facts that shape this plan

- `lar_plugin_api::testing` has `FakeBackend` and `fake_ctx`; F0 extends them (D96).
- Plugin configs use integers with the unit in the key (`outage_secs`, `max_duration_mins`), not duration strings. This plan follows that.
- The monitor alerts only when a plugin stays `Down` for 10 minutes, not on `Degraded`. Hence D102's push is an automation.
- `lar call <action> [targets] --data JSON` runs an action from the CLI; `lar history <entity>` shows the recorded states.
- **Restart the live service only between runs:** not within 10 minutes of 00:00 (midnight tasks and the new auto-arm), 03:30 (AirPlay self-test), 04:00 (the new auto-disarm), 06:45 (Wakeup), 19:30 (Bedtime) or 21:15 (the dishwasher-door check). A scratch hub uses API port 18124.
- **Disk: 22 GB free** on 2026-11-13. `~/.cache/lar-target` holds 10 GB and `~/.cache/lar-target-stale` another 10 GB; there are also nine empty stray directories named `lar-target… CARGO_…` from a broken command (§3.3).
- `dev/live-config/automations/dishwasher_door_open.yaml` is untracked, from another session. No card touches it.

---

## 3. How the work is split

### 3.1 Waves

```
Wave 1   F0  contracts + skeletons: Ctx.state, Ctx.subscribe, plugins/alarm      ┐ 4 agents at once;
         AT  start trigger         (needs nothing from F0)                         │ AT, WS and UI code
         WS  web sessions          (needs nothing from F0)                         │ against §5 only
         UI  alarm page            (needs nothing from F0)                         ┘
         L0  Jim's answers: done 2026-11-14 (D114)
         │
Wave 2   MA  alarm state machine (needs F0) · CL CLI (needs nothing; starts when a slot frees)
         │
Wave 3   AP  alarm plugin (needs MA)
         │
Wave 4   E   end to end, live config, CI, footprint, docs (needs every card)
         │
Wave 5   going live with Jim: the alarm quietly, phones, the drills, the first midnight, write-back
```

Critical path: F0 → MA → AP → E → wave 5. Eight agent cards in all.

### 3.2 Why this split works

As in Phases 1–6: contracts are frozen first, every file has exactly one owner, every boundary has a fake, and every judgment call is decided in the card.

- **Pure logic is split from the I/O.** The alarm machine (MA) touches no clock and no bus, so its card gives exact cases and invariants. The plugin (AP) only wires it to `Ctx`.
- **Three cards need nothing from F0's code.** The start trigger (AT), the web sessions (WS) and the alarm page (UI) work in other crates and depend only on the names and shapes in §5, so they start beside F0. The CLI (CL) is the same, and starts when a slot frees.
- **Seams:** the alarm plugin sees the house only through `Ctx` (`FakeBackend` in tests); the web page and the CLI see the alarm only through the hub's states and actions (the `lar-api` test hub and a stub API in tests).
- **The end-to-end test runs the shipped YAML** against `mock-zwave`, `mock-ntfy`, `mock-deco` and `mock-airplay`, so the automations are tested as Jim will run them.

### 3.3 Orchestrator checklist

Same as Phase 6 §3.3, with these changes:
- Each chunk is an `Agent` call with `model: sonnet` and `isolation: worktree`. Its prompt is **§4 + §5 + its card**. Agents may read the main plan, this plan's §1–§2 and the Phase 1–6 plans for background.
- Each brief starts with `git merge --ff-only main` and the card's own `CARGO_TARGET_DIR`.
- **Free disk space before wave 1:** delete `~/.cache/lar-target-stale` (10 GB, an old build cache) and the nine empty `~/.cache/lar-target… CARGO_…` directories, and `cargo clean` the shared `~/.cache/lar-target`. Keep 15 GB free: `df -h ~` before each batch, and delete a card's target directory as soon as it is merged.
- **At most 4 agents at once** (8 GB of RAM, §2.5 of the Phase 6 plan).
- Review every diff against its card before merging. Send fixes back to the **same** agent with `SendMessage`.
- After each merge, run §4 rule 8 for the whole workspace, plus `cargo deny check`.
- **No agent arms the alarm or plays a sound** (D112).
- **Nothing restarts the live service before wave 5.** No card touches the other plugins, `lar-history` or `lar-airplay`.

### 3.4 Cargo.lock

F0 adds the `lar-plugin-alarm` crate and `tokio` to `lar-plugin-api`. No other chunk adds a crate. If a merge conflicts on `Cargo.lock`, take `main`'s and run `cargo check --workspace`.

---

## 4. Rules for every chunk (paste into every brief)

1. **Read first:** main plan §1, §3, §4.6 and §5; this plan's §1, §2, §5 and your card. Before using a crate, read its docs.rs page for the pinned version (`tokio` 1.54, `serde_json` 1, `schemars` 1, `serde-saphyr` 2, `jiff` 0.2, `axum` 0.8, `minijinja` 2, `ring` 0.17 may be newer than you remember). **References**, read for facts only, never copied as code: Home Assistant's `alarm_control_panel` and Manual Alarm documentation (state names, attributes, feature bits), ntfy's publishing documentation (priorities), RFC 6265 (cookies). **Never open GPL source.** If a fact seems to exist only there, report it as an open question. Cite the page or section for every outside fact you rely on, in a comment and in your report.
2. **Stay in your files.** Edit only the files your card says you own. If you need a change anywhere else, especially to a §5 contract, don't make it. Finish what you can, and put a "contract change request" with the exact diff in your report.
3. **No new dependencies** beyond `[workspace.dependencies]`.
4. **Lar runs on tokio's single-threaded (`current_thread`) runtime. Never block it:** no `std::thread::sleep`, no CPU-heavy work, and never hold a `std::sync` lock across `.await`. Every long-running loop also watches for cancellation and exits within 1 s of it.
5. **Errors:** no `unwrap()`/`expect()` outside tests, unless a comment says why it can't fail. No `unsafe` (the workspace forbids it). `thiserror` types for public errors; `anyhow` only in binaries, mocks and tests. Every parser of outside input (YAML, form fields, stored JSON) returns an error for odd input; nothing panics on it.
6. **Secrets never leak.** Session ids, CSRF tokens, the password hash and the API token never appear in logs, errors, health reasons, `Debug` output or test snapshots. Write a test that proves it where your card holds one.
7. **Tests are deterministic.**
   - **No real alarm and never a sound** (D112). Nothing talks to the live service.
   - Timing logic uses `#[tokio::test(start_paused = true)]` with fakes. Tests that run the real binary use real time, and each waits as little as it can.
   - Never depend on the machine's time zone: set the hub's time zone in the test config.
8. **Done** means all three pass in your worktree, and then you commit to your branch (replace `<card>` with your card's name in lowercase):
   ```
   CARGO_TARGET_DIR=/Users/jimhe/.cache/lar-target-<card> CARGO_PROFILE_DEV_DEBUG=0 CARGO_BUILD_JOBS=4 PATH=/Users/jimhe/.cargo/bin:/usr/bin:/bin cargo fmt --all --check
   CARGO_TARGET_DIR=/Users/jimhe/.cache/lar-target-<card> CARGO_PROFILE_DEV_DEBUG=0 CARGO_BUILD_JOBS=4 PATH=/Users/jimhe/.cargo/bin:/usr/bin:/bin cargo clippy -p <your crate> --all-targets --all-features -- -D warnings
   CARGO_TARGET_DIR=/Users/jimhe/.cache/lar-target-<card> CARGO_PROFILE_DEV_DEBUG=0 CARGO_BUILD_JOBS=4 PATH=/Users/jimhe/.cargo/bin:/usr/bin:/bin cargo test -p <your crate> --all-features
   ```
   Your shell rejects `source`, heredocs and `$HOME`; write files with the Write tool. Don't build `--release` unless your card says so.
9. **Docs:** a one-line doc comment on every public item. Comments explain *why*, not what.
10. **Report back** in at most 40 lines: what you built and the files you touched; the number of tests and their result, and the exact commands you ran; anything that differs from your card, and why; contract change requests and open questions; the outside facts you looked up, with their sources.

---

## 5. Contracts (written by F0, frozen once it merges)

Signatures are binding. F0 makes them compile, using `todo!()` where another card owns the body. Pseudocode in `/* … */` shows intent, not exact fields. Every public data type derives `Clone, Debug, PartialEq`, plus `Eq` where it can. AT, WS, UI and CL start before F0 merges; for them §5 is the contract, and they don't use F0's code.

### 5.1 Workspace changes

| Change | Notes |
|---|---|
| New crate | `plugins/alarm` (`lar-plugin-alarm`). Add it to `members` and to `[workspace.dependencies]` as a path dependency. |
| `lar-plugin-api` | Adds `tokio` (`sync`) as a normal dependency, for `broadcast::Receiver`. |
| `lar-plugin-alarm` dependencies | `lar-plugin-api`, `async-trait`, `anyhow`, `jiff` (its `serde` feature is on in the workspace), `schemars`, `serde`, `serde_json`, `thiserror`, `tokio`, `tracing`. Dev: `lar-plugin-api` (`testing`), `tokio` (`test-util`). |
| `lar` | Feature `alarm = ["dep:lar-plugin-alarm"]`, in `default`; `plugins.rs` gains it. |
| External crates | None. `deny.toml` doesn't change; if `cargo deny check` fails, F0 reports it and stops. |

### 5.2 File ownership

```
Cargo.toml                                                                                      [F0]
crates/lar-plugin-api/  Cargo.toml  src/ctx.rs  src/testing.rs  src/lib.rs  (in full)             [F0]
crates/lar-core/        src/backend.rs (the D96 parts)  tests/ctx_reach.rs                        [F0]
crates/lar/             Cargo.toml  src/plugins.rs                                                [F0]
                        src/cli.rs (the alarm subcommand)  tests/alarm_cli.rs                     [CL]
                        tests/alarm_e2e.rs                                                        [E]
plugins/alarm/          Cargo.toml  src/config.rs (in full)  tests/schema.rs                      [F0]
                        src/lib.rs (entity ids, Setup in full; the rest todo!())                  [F0]
                        src/machine.rs (signatures) → (bodies)  src/machine_tests.rs  src/machine_props.rs  [F0 → MA]
                        src/lib.rs (bodies)  src/plugin_tests.rs                                  [AP]
crates/lar-config/      src/model.rs  src/parse.rs  tests/load.rs (the start trigger only)         [AT]
crates/lar-automation/  src/trigger/mod.rs  src/trigger/start.rs (new)  src/runner.rs (only if needed)  tests/trigger_start.rs  [AT]
crates/lar-api/         src/auth.rs (sessions only)  tests/sessions.rs                            [WS]
                        src/ui/alarm.rs  src/ui/mod.rs  templates/alarm.html  templates/base.html
                        templates/status.html  templates/style.css  tests/ui_alarm.rs             [UI]
dev/live-config/plugins/alarm.yaml  dev/live-config/automations/alarm_*.yaml
dev/ci-config/**  .github/workflows/ci.yml  budgets.toml  bench/BASELINE.md  docs/alarm.md        [E]
phase-7-plan.md §2, §15                                                                           [the orchestrator]
```

### 5.3 Core: what a plugin may read and watch (F0 writes it in full)

```rust
// lar-plugin-api, ctx.rs
impl Ctx {
    /// The current state of any entity, whoever owns it.
    pub fn state(&self, entity_id: &str) -> Option<Arc<State>>;
    /// Every later event on the bus. On `RecvError::Lagged`, re-read what you need with `state`.
    pub fn subscribe(&self) -> tokio::sync::broadcast::Receiver<Event>;
}

pub trait CtxBackend {
    /* the existing six methods, unchanged */
    /// Default: None.
    fn state(&self, _entity_id: &str) -> Option<Arc<State>> { None }
    /// Default: a receiver whose sender is already gone (its first `recv` is `Closed`).
    fn subscribe(&self) -> tokio::sync::broadcast::Receiver<Event>;
}
```

- **`CoreBackend`** reads `state` from its `StateMachine` and subscribes on its `Bus`.
- **`FakeBackend`** gains: `states: Mutex<BTreeMap<String, Arc<State>>>`; a `broadcast::Sender<Event>` (capacity 1,024); `set_state(entity, state, attributes)`, which stores the state and sends `StateChanged`; and `publish`, which now does the same (and still records into `published`).

### 5.4 The alarm plugin: config and machine

```rust
// plugins/alarm/src/config.rs (F0, in full)
#[derive(Clone, Debug, PartialEq, Deserialize, JsonSchema)] #[serde(deny_unknown_fields)]
pub struct AlarmConfig {
    #[serde(default = "default_name")] pub name: String,          // "Security"; 1–64 characters
    pub modes: BTreeMap<Mode, ModeConfig>,                         // at least one
    pub sensors: Vec<SensorConfig>,                                // 1–64, no duplicate entity
    #[serde(default = "default_trigger_mins")] pub trigger_mins: u32,   // 30; 1–120
    #[serde(default)] pub open_sensors: OpenPolicy,                // bypass
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")] pub enum Mode { Home, Away, Night }   // this order everywhere
#[derive(Clone, Debug, Default, PartialEq, Deserialize, JsonSchema)] #[serde(deny_unknown_fields)]
pub struct ModeConfig { #[serde(default)] pub exit_delay_secs: u32, #[serde(default)] pub entry_delay_secs: u32 }  // 0–600 each
#[derive(Clone, Debug, PartialEq, Deserialize, JsonSchema)] #[serde(deny_unknown_fields)]
pub struct SensorConfig {
    pub entity: EntityId,                       // must be binary_sensor.*
    #[serde(default)] pub modes: Vec<Mode>,     // empty = every configured mode; each must be configured
    #[serde(default)] pub instant: bool,
    pub tamper: Option<EntityId>,               // binary_sensor.*
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, JsonSchema)] #[serde(rename_all = "lowercase")]
pub enum OpenPolicy { #[default] Bypass, Refuse }
impl AlarmConfig {
    pub fn validate(&self) -> Result<(), String>;      // each error names its field
    pub fn entity_id(&self) -> EntityId;               // alarm_control_panel.<slugify(name)>
    pub fn switch_id(&self) -> EntityId;               // switch.<slugify(name)>_auto_arm
    pub fn watches(&self, sensor: &EntityId, mode: Mode) -> bool;
}
```

Jim's config (E installs it; Jim confirmed every door in both modes, D114):

```yaml
# plugins/alarm.yaml
name: Security
modes:
  away: {exit_delay_secs: 60, entry_delay_secs: 60}
  home: {}
trigger_mins: 30
open_sensors: bypass
sensors:
  - {entity: binary_sensor.front_door, tamper: binary_sensor.front_door_tamper}
  - {entity: binary_sensor.garage_side_door, tamper: binary_sensor.garage_side_door_tamper}
  - {entity: binary_sensor.garage_front_door, tamper: binary_sensor.garage_front_door_tamper}
  - {entity: binary_sensor.master_sliding_door, tamper: binary_sensor.master_sliding_door_tamper}
  - {entity: binary_sensor.family_sliding_door, tamper: binary_sensor.family_sliding_door_tamper}
```

```rust
// plugins/alarm/src/machine.rs (F0 signatures, MA bodies). No clock, no I/O, no tokio.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Reading { Open, Closed, Missing }            // "on" / "off" / anything else or no entity
pub trait View {
    fn reading(&self, sensor: &EntityId) -> Reading;
    fn tampered(&self, tamper: &EntityId) -> bool;    // state "on"
    fn name(&self, entity: &EntityId) -> String;      // friendly_name, else the entity id
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Phase { Disarmed, Arming, Armed, Pending, Triggered }
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Machine {
    pub phase: Phase,
    pub mode: Option<Mode>,                  // Some in Arming/Armed/Pending; in Triggered, the mode to go back to
    pub since: Timestamp,                    // when the phase began
    pub until: Option<Timestamp>,            // Some exactly in Arming, Pending, Triggered
    pub bypassed: BTreeSet<EntityId>,
    pub triggered_by: Option<EntityId>,      // sensor or tamper entity; None for a panic
    pub changed_by: Option<String>,
    pub last_arm_failure: Option<(String, Timestamp)>,
    pub last_event: Option<(String, Timestamp)>,   // "missed_entry"
}
pub enum Input<'a> {
    Arm { mode: Mode, force: bool, by: &'a str },
    Disarm { by: &'a str },
    Panic { by: &'a str },
    Sensor { entity: &'a EntityId, from: Reading, to: Reading },
    Tamper { entity: &'a EntityId, on: bool },
    Deadline,                                // at or after `until`; ignored before it
    Restored,                                // once, after loading from kv (D104)
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome { Changed, Unchanged, Refused(String) }
impl Machine {
    pub fn new(now: Timestamp) -> Machine;   // Disarmed
    pub fn step(&mut self, cfg: &AlarmConfig, view: &dyn View, input: Input<'_>, now: Timestamp) -> Outcome;
    pub fn state(&self) -> &'static str;     // the HA state string (D98)
    pub fn attributes(&self, cfg: &AlarmConfig, view: &dyn View) -> Attributes;   // §5.5
}
```

### 5.5 The panel and the switch

**The panel:** `alarm_control_panel.security`, friendly name "Security". State strings: `disarmed`; `arming`; `armed_home`, `armed_away`, `armed_night`; `pending`; `triggered`.

| Attribute | Value |
|---|---|
| `mode` | `home`, `away`, `night` or null: the armed (or arming) mode; in `triggered`, the mode it goes back to |
| `modes` | the configured modes, in the order home, away, night |
| `until` | RFC 3339, or null: the end of the exit delay, the entry delay or the trigger time |
| `changed_by` | text or null |
| `triggered_by`, `triggered_by_name` | entity id and its friendly name, `panic` and "Panic button", or null |
| `open_sensors` | friendly names of the configured doors that are open now (all of them while disarmed; the watched ones otherwise) |
| `bypassed` | friendly names of the bypassed doors |
| `unavailable_sensors` | friendly names of configured doors that are `unavailable`, `unknown` or missing |
| `last_arm_failure`, `last_arm_failure_at` | text and RFC 3339, or null |
| `last_event`, `last_event_at` | `missed_entry` and RFC 3339, or null |
| `open_sensor_policy` | `bypass` or `refuse` (the config's `open_sensors`), so the web page knows whether to offer "force" |
| `auto_arm_switch` | the switch's entity id (`switch.security_auto_arm`), so the web page and the CLI find it |
| `code_arm_required` | false |
| `code_format` | null |
| `supported_features` | HA's bits: arm home 1, arm away 2, arm night 4, trigger 8 (Jim's config: 11) |

**Panel actions** (entity actions on domain `alarm_control_panel`, aimed at the panel): `alarm_arm_home`, `alarm_arm_away`, `alarm_arm_night`, `alarm_disarm`, `alarm_trigger`. Data: `force` (bool, default false), `changed_by` (text, at most 64 characters; default "automation"), `code` (ignored). Arming a mode that isn't configured is `BadData("night mode is not configured")`. A refusal is `BadData(<reason>)`. The response is `{"state": "...", "until": "..." | null, "bypassed": [...]}`.

**The switch (D106):** `switch.security_auto_arm`, friendly name "Security auto-arm", state `on` or `off`, no other attributes. `on` at first start; afterwards whatever `kv` key `auto_arm` holds. Entity actions `switch.turn_on` and `switch.turn_off`, aimed at the switch; the response is `{"state": "on" | "off"}`. Turning it to the state it already has is a success that changes nothing.

**Health:** `Ok` "disarmed; 5 doors watched" (or the armed state); `Degraded` naming each unavailable or missing door; never `Down` while the config is valid.

### 5.6 The start trigger (AT)

```yaml
triggers:
  - trigger: homeassistant      # HA's syntax; `trigger: lar` means the same
    event: start
```

`Trigger::Start { common: Common }` in `lar-config`. It fires once per automation, right after the runner has armed every trigger at start-up, so plugins are set up and restored states are in place. `trigger.platform` is `homeassistant`, `trigger.event` is `start`. `event: shutdown` and any other value are config errors naming the field ("Lar supports only `start`").

### 5.7 Web sessions (WS)

- **Storage:** one `kv` key in `Auth`'s existing store, `web_sessions`: a JSON map from the session id's SHA-256 digest (64 lowercase hex characters, `ring::digest`) to `{"csrf": "...", "expires": <Unix seconds>, "created": <Unix seconds>}`. The raw id lives only in the cookie. Written on login, logout, renewal and when an expired entry is dropped. A value that doesn't parse is treated as no sessions, with one `warn!` that doesn't quote it.
- **Life:** 90 days from login. A request whose session has less than 45 days left renews it to 90 days from now, stores it, and the response carries a fresh `Set-Cookie` with `Max-Age` 90 days. The cookie keeps its flags (`HttpOnly; SameSite=Strict; Path=/`).
- **Limit:** at most 32 sessions; a new login past that drops the one with the oldest `created`.
- **Clock:** expiry uses wall-clock time (`jiff::Timestamp`), not `Instant`, so it survives restarts. `Auth` takes its time from a clock function that tests can replace; F0 doesn't touch this.
- Nothing else about login changes: the password, the throttle, the API token and the CSRF check stay as they are.

### 5.8 The alarm's automations (E writes them; listed here so every card knows the names)

| File | Trigger | What it does |
|---|---|---|
| `alarm_siren.yaml` | panel `to: triggered`; and `trigger: homeassistant, event: start` with the condition "panel is `triggered`" | `script.homepod_siren` (both triggers). On the state trigger only: `notify.ntfy` priority 5, title "🚨 Intruder: Front door" (from `triggered_by_name`), message with the time and the open doors. Mode `single`. |
| `alarm_stop.yaml` | panel `from: [triggered, pending]` `to: disarmed`; and `from: triggered` to any `armed_*` | `script.homepod_siren_stop`; ntfy priority 3: "Alarm disarmed by web UI" or "Siren stopped after 30 minutes; still armed away". Every step `continue_on_error`. |
| `alarm_entry.yaml` | panel `to: pending` | ntfy priority 4: "Front door opened. Disarm within 60 s." |
| `alarm_armed.yaml` | panel `to: [armed_home, armed_away, armed_night]` from `disarmed` or `arming` | ntfy priority 2: "Armed home (auto-arm)" or "Armed away (web UI)"; priority 4 and the door names when `bypassed` isn't empty |
| `alarm_problems.yaml` | attribute `last_arm_failure` changes; attribute `unavailable_sensors` changes while armed; attribute `last_event` becomes `missed_entry` | ntfy priority 4 with the text |
| `alarm_auto_arm.yaml` | 00:00:00 | Only if the panel is `disarmed`. Switch `off` → ntfy priority 2 "Auto-arm is off, so the alarm stays off tonight." and stop. `binary_sensor.adult_home` `off` → ntfy priority 3 "Nobody is home, so the alarm was not armed." and stop. Otherwise `alarm_control_panel.alarm_arm_home` aimed at the panel with `changed_by: auto-arm` (D107). |
| `alarm_auto_disarm.yaml` | 04:00:00 | Only if the panel is `armed_home` or `armed_night`: `alarm_disarm` with `changed_by: auto-disarm`. Never from away, `pending` or `triggered` (D107). |
| `alarm_reminder.yaml` | `binary_sensor.adult_home` `to: "off"` | If the panel is `disarmed`: ntfy priority 3 "Nobody is home and the alarm is off." It never arms. |

### 5.9 Web UI and CLI (UI, CL)

- **Routes:** `GET /ui/alarm`; `POST /ui/alarm/arm` (form fields `mode`, `force`, `csrf`), `POST /ui/alarm/disarm` (`csrf`), `POST /ui/alarm/auto_arm` (`on` = `1` or `0`, `csrf`). All go through `Hub::call` with `changed_by: "web UI"` (the switch actions take no data). A nav link "Alarm" in `base.html`. The status page shows "Alarm: Armed away since 10:02 PM" (or "No alarm configured").
- **CLI:** `lar alarm` (status: state, mode, until, open, bypassed and unavailable doors, auto-arm on or off), `lar alarm arm <home|away|night> [--force]`, `lar alarm disarm`, `lar alarm trigger --yes` (refuses without `--yes`: it sounds the siren), `lar alarm auto-arm <on|off>`. A refusal exits 1 with the reason. `changed_by` is "lar CLI".

---

## 6. Wave 1

### F0: Contracts and skeletons

- **Owns:** the [F0] files in §5.2.
- **Steps:**
  1. The workspace changes in §5.1; `cargo tree -d`; `cargo deny check`.
  2. §5.3 in full: `Ctx`, the `CtxBackend` defaults, `CoreBackend`, `FakeBackend`. Re-export what plugins need from `lar_plugin_api`.
  3. `plugins/alarm`: `config.rs` in full; `lib.rs` with the plugin struct, `entity_id`, `switch_id`, and `setup` declaring the panel and the switch and their seven entity actions (in full), the rest `todo!()`; `machine.rs` signatures.
  4. `crates/lar`: the feature and the `plugins.rs` entry.
- **Tests:**
  - `crates/lar-core/tests/ctx_reach.rs` (two small test plugins under a real `Supervisor` with `MemoryKv` and a `FakeClock`): plugin B's `ctx.state("switch.a")` sees plugin A's publish; a receiver B took in `setup` receives the `StateChanged` that A publishes in `run`; `state` of an unknown entity is `None`.
  - `FakeBackend`: `set_state` and `publish` both update `state()` and reach a subscriber; the default `CtxBackend::state` is `None`, and the default `subscribe` returns `Closed` on the first `recv`.
  - `plugins/alarm/tests/schema.rs`: the §5.4 example parses; defaults (name "Security", 30 minutes, `bypass`, delays 0); `entity_id()` is `alarm_control_panel.security` and `switch_id()` is `switch.security_auto_arm`; `validate` rejects no modes, no sensors, 65 sensors, a duplicate sensor, a sensor that isn't `binary_sensor.*`, a tamper that isn't `binary_sensor.*`, a sensor mode that isn't configured, delays of 601, `trigger_mins` 0 and 121, an empty name and an unknown field, each naming the field; `watches` follows `modes` (empty = all). `setup` declares two entities and seven actions.
  - `plugins::compiled_in()` contains `alarm`; `new_plugin` gives the right domain.
- **Done when:** `cargo check --workspace --all-targets --all-features` and `cargo test --workspace --all-features` pass (tests that reach a `todo!()` are `#[ignore = "until card <X>"]`, listed in the report), and `cargo deny check` is clean.
- **Size:** about 600 lines, mostly declarations.

### AT: The start trigger

- **Needs:** nothing (starts beside F0). **Owns:** §5.2's [AT] files.
- **Build:** §5.6. Parse `trigger: homeassistant` and `trigger: lar` with `event`; add the variant to every match; arm it so it fires once, after all of the automation's other triggers are armed, at runner start. Validation goes through the existing `Runner::validate`, so `lar check` reports errors.
- **Tests:**
  1. Both spellings parse to `Trigger::Start`; `event: shutdown` → an error naming `event`; a missing `event` → an error; an unknown key → an error.
  2. An automation with only a start trigger runs once at runner start (`FakeClock`), with `trigger.platform` "homeassistant" and `trigger.event` "start" in its variables.
  3. With a condition on a state restored before start, the condition sees it (one run when it's true, none when it's false).
  4. `enabled: false` → no run.
  5. Two automations with start triggers both run once.
  6. An automation with a start trigger and a state trigger: the start run, then a run per state change, as usual.
- **Size:** about 250 lines.

### WS: Web sessions that survive restarts

- **Needs:** nothing (starts beside F0). **Owns:** `crates/lar-api/src/auth.rs` (the session parts and the auth middleware's cookie renewal), `crates/lar-api/tests/sessions.rs`.
- **Build:** §5.7 and D110. Read `auth.rs` first: `Auth` already holds `kv: Arc<dyn Kv>` (for the password hash), `create_session`, `session_for_cookie`, `end_session` and the middleware `require_auth`. Keep their callers' signatures; change what is stored and where. Renewal happens in the middleware: it learns from the lookup that the session was renewed and adds the `Set-Cookie` header to the response. `Auth::new` is synchronous but `Kv::get` is async, so load `web_sessions` once, on the first request that needs it (for example with a `tokio::sync::OnceCell`), and serve every later lookup from that in-memory copy. `Kv::put` is a queued, synchronous write: write through on every change.
- **Tests** (the `lar-api` test helpers, a `MemoryKv`, and a replaceable clock):
  1. Log in, then build a new `Auth` on the same `kv` (a restart): the same cookie still opens `/ui/`, and the page's CSRF token is the same one.
  2. The stored map's keys are 64 lowercase hex characters, and none of them, nor any value, contains the cookie's id.
  3. 91 days after login, the cookie is refused (redirect to `/login`) and its entry is gone from `kv`.
  4. A request 46 days after login carries a `Set-Cookie` with `Max-Age=7776000`, and the stored `expires` is 90 days after that request; a request 10 days after login carries no `Set-Cookie` and writes nothing to `kv`.
  5. Logout removes the entry from `kv`; a restart afterwards doesn't bring it back.
  6. 33 logins: 32 entries stored; the first login's cookie no longer works; the 33rd's does.
  7. A `web_sessions` value that isn't valid JSON: no sessions, no panic, and a new login works and replaces it.
  8. Every existing `lar-api` test still passes (API token, CSRF, the login throttle, setup).
  9. `Debug` of `Auth` shows no session id and no CSRF token.
- **Size:** about 250 lines plus tests.

### UI: The alarm page

- **Needs:** nothing (starts beside F0). **Owns:** §5.2's [UI] files.
- **Build:** §5.9 and D111. The page finds the panel as the first `alarm_control_panel.*` entity and the switch through the panel's `auto_arm_switch` attribute. Times are shown in the hub's time zone, as `presence.rs` does ("until 10:02:31 PM"). **Phone first:** one column; buttons at least 48 px tall and full width; when the alarm isn't `disarmed`, a red Disarm button comes first, above everything else; then one button per configured mode (from `modes`); the "Arm even if a door is open" checkbox only when `open_sensor_policy` is `refuse`; then the auto-arm switch as "Auto-arm at night: On" with a "Turn off" button (or "Off" with "Turn on"). Styles go in `style.css` under an `.alarm` class, so other pages don't change. A `BadData` error from the hub is shown on the page with a 422. The `<title>` is "Alarm – Lar", so the page reads well when added to an iPhone's Home Screen.
- **Tests** (the `lar-api` test hub, as the presence tests use):
  1. `/ui/alarm` with the panel `armed_away` (`until` set, `bypassed` ["Front door"], `unavailable_sensors` ["Garage side door"], switch `on`): shows "Armed away", the until time in America/Los_Angeles, both names, the Disarm button before the Arm buttons, buttons Arm home and Arm away, "Auto-arm at night: On", and no force checkbox (`open_sensor_policy` `bypass`); with `refuse`, the checkbox is there.
  2. `disarmed`: no Disarm button.
  3. No panel → 200 with "No alarm configured".
  4. `POST /ui/alarm/arm` with `mode=away`, `force=on` and a good csrf → the hub got `alarm_control_panel.alarm_arm_away` aimed at the panel with `{"force": true, "changed_by": "web UI"}` and a 303 back to `/ui/alarm`; without csrf → 403 and no call.
  5. `POST /ui/alarm/disarm` → `alarm_disarm` with `changed_by: "web UI"`.
  6. `POST /ui/alarm/auto_arm` with `on=0` → `switch.turn_off` aimed at `switch.security_auto_arm`; `on=1` → `switch.turn_on`; `on=2` → 400 and no call.
  7. The hub answers `BadData("Front door is open")` → 422 page containing that text.
  8. `<meta http-equiv="refresh"` is present in `arming`, `pending` and `triggered`, and absent in `disarmed` and `armed_away`.
  9. The status page shows "Alarm: Armed away since …"; the nav has "Alarm" when a panel exists and not otherwise.
- **Size:** about 400 lines.

### L0: Jim's answers (done on 2026-11-14)

1. **The three scope answers:** D95.
2. **The doors and the modes** (§2.1): all five doors in away and home, none `instant`, every tamper on. Jim: *"Everything."* **Late arrivals:** no entry delay in home mode. Jim: *"No need for 30s delay. Just trigger."* After midnight, anyone coming home disarms on the web page before opening a door (their phone reaches it once it joins the home Wi-Fi), or someone turns auto-arm off for that night.
3. **The 04:00 auto-disarm** disarms only home mode, never away (D107). Jim asked for no change.
4. **The leak siren** (open since Phase 6, L0 step 5): no. Jim: *"the flood sensors should not be part of the security system."* The leak push stays as it is.
5. **Phone settings for ntfy:** none. Jim: *"No worries. The siren is the main thing we need."*
6. **The drills:** after every card is merged and the alarm is live (wave 5, steps 4–7). The orchestrator asks Jim for a time and a volume then, and plays nothing before his go.

---

## 7. Wave 2 (2 chunks: MA, CL)

### MA: The alarm state machine

- **Needs:** F0. **Owns:** `plugins/alarm/src/machine.rs` (bodies), `src/machine_tests.rs`, `src/machine_props.rs`.
- **Build:** §5.4, §5.5 and D99–D104. The rules, in one place:
  - **Arm** (`Arm`): refused in `Pending` and `Triggered` ("disarm first"); a mode that isn't configured → `Refused`. The same mode while `Armed` or `Arming` → `Unchanged`. Otherwise: with an exit delay → `Arming` with `until = now + exit` and `bypassed` cleared (it is worked out again at the end); without → become armed at once (below). `changed_by = by`.
  - **Becoming armed** (at the end of `Arming`, or at once): the watched doors that read `Open` are the "open set". `bypass` policy (or `force`): `Armed`, `bypassed` = the open set. `refuse` without `force` and a non-empty open set: at arm time → `Refused("Front door and Garage side door are open")` and `last_arm_failure` set; at the end of the exit delay → `Disarmed` with `last_arm_failure` "Couldn't arm away: Front door is open". Names come from `View::name`, joined with ", " and " and ".
  - **Sensors** (`Sensor`): only watched doors in the current mode count. A bypassed door that reads `Closed` leaves `bypassed` (watched again). An opening is `to: Open` from `Closed` or `Missing`. In `Armed`: an opening of a non-bypassed door → `Pending` (`until = now + entry`) when the mode's entry delay is > 0 and the door isn't `instant`, else `Triggered`. In `Pending`: an `instant` door's opening → `Triggered`; others change nothing. In `Arming`, `Triggered` and `Disarmed`: nothing.
  - **Tamper** (`Tamper on`): in `Arming`, `Armed` and `Pending` → `Triggered`. Otherwise nothing.
  - **Triggered:** `until = now + trigger_mins`, `triggered_by` set, `mode` kept. **Panic** from any state → `Triggered` with `triggered_by` None; `mode` = the armed mode if there was one (from `Arming` too), else None.
  - **Deadline** (only when `now >= until`): `Arming` → become armed; `Pending` → `Triggered` with `triggered_by` = the door that started the entry delay; `Triggered` → `Armed` in `mode` with the open watched doors bypassed (both policies), or `Disarmed` when `mode` is None.
  - **Disarm:** from every state → `Disarmed`; clears `until`, `mode`, `bypassed` and `triggered_by`; keeps `last_arm_failure` and `last_event`.
  - **Restored** (D104): `Arming` overdue → become armed; `Pending` overdue by less than `trigger_mins` → `Triggered` with `until = old until + trigger_mins`; overdue by more → `Armed` with `last_event = ("missed_entry", now)`; `Triggered` overdue → as its Deadline; anything not overdue → `Unchanged`.
- **Tests** (`machine_tests.rs`; config: away 60/60, home 0/0; doors F = front, S = slider, G = garage with `modes: [away]`, T = F's tamper; a `MapView`):
  1. `new`: `disarmed`; the §5.5 attributes for disarmed match a golden JSON exactly (`supported_features` 11, `modes` ["home", "away"], `auto_arm_switch` "switch.security_auto_arm").
  2. Arm away → `arming`, `until` +60 s, `changed_by` set; Deadline at +59 s → `Unchanged`; at +60 s → `armed_away`.
  3. Arm home → `armed_home` at once.
  4. Arm away with F open, F still open at +60 s → `armed_away`, `bypassed` [F]; F closes → `bypassed` []; F opens → `pending`.
  5. F open at arm time but closed by +60 s → `armed_away`, nothing bypassed.
  6. `refuse`: arm home with F open → `Refused` naming "Front door"; stays `disarmed`; `last_arm_failure` set. With `force` → `armed_home`, `bypassed` [F]. Arm away with F open at +60 s → `disarmed`, `last_arm_failure` "Couldn't arm away: Front door is open".
  7. `armed_away`, F opens → `pending` (`until` +60 s, the entry delay); Deadline → `triggered`, `triggered_by` F, `until` +30 min; Deadline → `armed_away`.
  8. `armed_home`, S opens → `triggered` at once.
  9. S `instant`: in `armed_away`, S opens → `triggered` at once; in `pending` (from F), S opens → `triggered`.
  10. `armed_home`, G opens → `Unchanged` (G isn't watched in home).
  11. `arming`: F opens → `Unchanged`; T on → `triggered`.
  12. `disarmed`: T on → `Unchanged`.
  13. `pending` from F; S (not instant) opens → `Unchanged`, `until` unchanged.
  14. Disarm from each of the five phases → `disarmed`, `until` None, `bypassed` empty.
  15. Panic from `disarmed` → `triggered` with `mode` None; after 30 min → `disarmed`. Panic from `armed_home` → after 30 min → `armed_home`.
  16. Arm in `pending` and in `triggered` → `Refused("disarm first")`. Arm away while `armed_away` → `Unchanged`. Arm away while `armed_home` → `arming`, then `armed_away`.
  17. `armed_away`: F `Closed` → `Missing` → `Unchanged`, F in `unavailable_sensors`; F `Missing` → `Open` → `pending`. A missing entity in the config is listed the same way.
  18. Restored (the five D104 cases): arming overdue → `armed_away`; pending overdue 10 min → `triggered` with `until` = old `until` + 30 min; pending overdue 40 min → `armed_away` with `last_event` `missed_entry`; triggered overdue → `armed_away`; armed → `Unchanged`; disarmed → `Unchanged`.
  19. Night isn't configured: arm night → `Refused` "night mode is not configured".
  20. `Machine` round-trips through `serde_json` unchanged.
  21. The attributes for `armed_away` with F bypassed and G missing match a golden JSON exactly.
- **Property tests** (`machine_props.rs`): a seeded xorshift64 generator (written in the test). 10,000 runs of 50 random inputs each (every `Input` kind; random door readings on 4 doors including `Missing`; random clock steps of 0–120 s; random `refuse`/`bypass` and `instant` per run). The generator changes a door's reading only together with the matching `Sensor` input, as the plugin does. After every step:
  1. `until.is_some()` exactly when the phase is `Arming`, `Pending` or `Triggered`.
  2. `mode.is_some()` in `Arming`, `Armed` and `Pending`.
  3. After `Disarm`: `Disarmed`, `bypassed` empty.
  4. A step into `Triggered` came from a Deadline in `Pending`, a door opening with no entry delay or an `instant` door, a tamper, a panic, or a Restored overdue `Pending`.
  5. `Disarmed` → `Triggered` happens only by a panic.
  6. `bypassed` holds only doors watched in `mode`, and none of them reads `Closed`.
  7. `state()` is one of the seven state strings, and matches the phase and mode.
  8. Time never runs backwards in `since`.
  9. No step panics, and `attributes` always serialises.
- **Size:** about 450 lines of code and 700 of tests.

### CL: The CLI

- **Needs:** nothing (starts when a slot frees). **Owns:** §5.2's [CL] files.
- **Build:** §5.9. Through the API, as `lar call` and `lar presence` do. The switch is found through the panel's `auto_arm_switch` attribute. Exit 0 on success, 1 on a refusal or error (message on stderr), 2 on bad usage.
- **Tests** (a stub API, as `presence_cli.rs` does):
  1. `lar alarm` prints state, mode, until (local time), the open, bypassed and unavailable doors one per line, and "Auto-arm: on".
  2. `lar alarm arm away --force` sends the call with `force: true` and `changed_by: "lar CLI"`; `lar alarm arm sideways` → exit 2.
  3. A `BadData` answer → exit 1 with the reason.
  4. `lar alarm trigger` without `--yes` → exit 2, no call; with it → `alarm_trigger`.
  5. `lar alarm disarm` → `alarm_disarm`.
  6. `lar alarm auto-arm off` → `switch.turn_off` aimed at `switch.security_auto_arm`; `lar alarm auto-arm maybe` → exit 2.
  7. No panel in the states → exit 1, "No alarm configured".
  8. `lar --help` lists `alarm`.
- **Size:** about 300 lines.

---

## 8. Wave 3

### AP: The alarm plugin

- **Needs:** MA. **Owns:** `plugins/alarm/src/lib.rs` (bodies), `src/plugin_tests.rs`.
- **Build:** D96–D106 and §5.5.
  - `setup`: validate; subscribe and keep the receiver for the first `run`; load the machine from `kv` key `machine` (or `Machine::new`) and the switch from key `auto_arm` (or `on`); step `Restored`; save. **Don't publish in `setup`:** the entities are declared only when `setup` returns, so a publish there fails with `NotOwned`. `run` publishes both entities first thing.
  - **One lock** (`std::sync::Mutex`) holds the machine, the switch and the last reading of each door and tamper. Every change, from `call` or from `run`, is: step → if changed, `kv_put_json` and `publish` → all under the lock (both are synchronous). A `tokio::sync::Notify` tells `run` to recompute its sleep.
  - `run`: loops over `select!` of the bus receiver, a sleep until `until` (from `ctx.now()`), the `Notify` and cancellation. A `StateChanged` for a configured door or tamper becomes `Sensor` or `Tamper` with the old and new readings. On `Lagged`, and at the start of every `run` after the first, re-read every door: a door whose reading moved from `Closed` or `Missing` to `Open` since the last one seen counts as an opening.
  - `call`: the five panel actions and the two switch actions; the target must be the matching entity. `force` must be a bool, `changed_by` text up to 64 characters (default "automation"); `code` ignored. `Refused` → `BadData`.
  - Health as §5.5, updated after every change.
- **Tests** (`FakeBackend` with `set_state`, paused tokio time; a helper advances tokio time and `FakeBackend::set_now` together):
  1. Setup declares the panel, the switch and seven entity actions; the first publishes are `disarmed` with the §5.5 attributes and the switch `on`.
  2. `alarm_arm_away` → `arming` published and `kv` saved; 60 s later → `armed_away` published.
  3. `armed_away`: `set_state(front_door, "on")` → `pending`; 60 s → `triggered`; 30 min → `armed_away`.
  4. A refusal (`refuse` policy, door open) → `BadData` naming the door; nothing published.
  5. `force: "yes"` and a 65-character `changed_by` → `BadData`; `code: "1234"` is ignored.
  6. Restart in the exit delay: a new plugin on the same backend, 30 s later → still `arming` with the same `until`; 30 s more → `armed_away`.
  7. Restart while `pending`, 10 min after the deadline → `triggered`; 40 min after → `armed_away` with `last_event` `missed_entry`.
  8. A door changes while the plugin isn't running (between two `run`s): the second `run` sees the opening and goes `pending`.
  9. `Lagged`: with a receiver forced to lag, a door opened during the lag is still seen.
  10. A configured door with no entity → health `Degraded` naming it, listed in `unavailable_sensors`.
  11. The panel's and the switch's own `StateChanged` events don't loop back.
  12. `switch.turn_off` → the switch publishes `off` and `kv` holds it; a new plugin on the same backend starts with `off`; `turn_off` again → success, nothing published; `switch.turn_on` aimed at the panel → `BadData`.
  13. Cancellation → `run` returns within 1 s.
- **Size:** about 500 lines plus tests.

---

## 9. Wave 4

### E: End to end, live config, CI, footprint and docs

- **Needs:** every agent card merged.
- **Owns:** §5.2's [E] files.
- **`tests/alarm_e2e.rs`** (the real binary, real time), modelled on `zwave_e2e.rs` and `deco_e2e.rs`, as three tests that run side by side. All use: `mock-zwave` with two `SimNode` doors (Front door with its tamper, Family sliding door), `mock-ntfy`, `mock-deco` (Jim's phone present; `poll_interval_secs: 1`, `consider_home_secs: 0`), one `mock-airplay` ("Kitchen"), and a config with `zwave`, `deco`, `alarm` (away 3/3 s, home 0/0, `trigger_mins: 1`), `ntfy`, `airplay`, `time_zone: UTC` and the §5.8 automations as shipped, with entity lists rewritten for the two doors and the one speaker.
  - **Test A** (under 60 s):
    1. READY; `lar alarm` shows `disarmed`, both doors closed and auto-arm on.
    2. `lar alarm arm away` → `arming`, then `armed_away` within 4 s; ntfy got "Armed away".
    3. The front door opens → `pending`; ntfy got the entry push; 3 s later `triggered`; the mock speaker prints audio; ntfy priority 5 names "Front door".
    4. `lar alarm disarm` → the mock speaker tears down within 3 s; `disarmed`; ntfy "Alarm disarmed by lar CLI".
    5. `lar alarm arm home`; the slider opens → `triggered` at once. SIGTERM while triggered, start again → still `triggered`, and the speaker plays again (the start trigger) without a second priority-5 push. Disarm.
    6. Slider open; `lar alarm arm away` → after 3 s `armed_away` with `bypassed` ["Family sliding door"], and ntfy priority 4 names it; the slider closes → `bypassed` empty. Disarm.
    7. `lar history alarm_control_panel.security --csv` lists the states in order.
  - **Test B** (about 70 s): tamper on while `armed_away` → `triggered`; after 1 minute → `armed_away`, and ntfy says the siren stopped after the trigger time. Disarm.
  - **Test C** (under 40 s): the midnight rules. The test's copies of `alarm_auto_arm.yaml` and `alarm_auto_disarm.yaml` get lists of `at:` times (UTC) a few seconds apart, one per step below, so a single start covers all four steps.
    1. Jim home, switch on → at the auto-arm time `armed_home` with `changed_by` "auto-arm" and a priority-2 push; at the auto-disarm time → `disarmed` with `changed_by` "auto-disarm".
    2. `lar alarm auto-arm off` → at the auto-arm time still `disarmed`, and the "Auto-arm is off" push. `lar alarm auto-arm on`.
    3. Jim's phone removed from `mock-deco` (`binary_sensor.adult_home` goes `off`; the reminder push arrives) → at the auto-arm time still `disarmed`, and the "Nobody is home" push.
    4. `lar alarm arm away` by hand → at the auto-disarm time still `armed_away`.
- **The web login across a restart:** one more step in Test A: set a password through `/setup`, log in through `/login` with `reqwest` (already a dependency of `lar`; carry the `lar_session` cookie by hand, since the workspace's `reqwest` has no cookie store), restart Lar, and `GET /ui/alarm` with the same cookie still answers 200 (D110).
- **Live config:** `plugins/alarm.yaml` (§5.4, exactly as Jim confirmed, D114) and the §5.8 automations with the real entity names and Jim's wording style (emoji title, place, local time). In the repo, `alarm_siren.yaml` and `alarm_auto_arm.yaml` ship with `enabled: true`; wave 5 turns them off on the live copy until their steps.
- **CI:** add `alarm` to `dev/ci-config`, so the footprint job runs it.
- **Footprint** (Mac, quiet machine): `cargo xtask size`, `startup` and `idle --duration 10m` on `dev/ci-config`. `cargo bloat --crates` for `lar_plugin_alarm` against D113's 100 KB. If the size grows past the 3 % ratchet, report and stop: the orchestrator decides with Jim.
- **Docs:** `docs/alarm.md`: modes, delays, bypass, what triggers, restarts, the midnight and 04:00 rules and the auto-arm switch, coming home late, the pushes, the web page (and adding it to the Home Screen), the CLI, drills.
- **Size:** about 550 lines plus measurements.

---

## 10. Launch order

| Step | Start | When |
|---|---|---|
| 0 | Free disk space (§3.3). L0 is done (D114). | now |
| 1 | F0, AT, WS, UI (4 agents) | now |
| 2 | MA | F0 merged |
| 3 | CL | the first free slot |
| 4 | AP | MA merged |
| 5 | E | every card merged |
| 6 | Wave 5 with Jim | E merged |

At most 4 agents at once. Each brief is §4 + §5 + the card, and starts with `git merge --ff-only main` and the card's own `CARGO_TARGET_DIR`.

---

## 11. Wave 5: Going live (main session with Jim)

Restart the service only in the windows of §2.3. The siren steps (4–7) are the drill Jim asked to do after everything in this phase is implemented (D114): they run only once every card is merged and steps 1–3 pass, at a time and a volume Jim picks then, and nothing plays before his go.

1. **Upgrade the service.** Build `--release`; **`rm` `~/.local/bin/lar`, then copy** the new binary; `lar service install --config "…/Lar"` (`docs/running-on-macos.md`). `lar status` shows every plugin as before.
2. **The alarm, quietly.** Install `plugins/alarm.yaml` and the §5.8 automations, with `alarm_siren.yaml` and `alarm_auto_arm.yaml` set to `enabled: false` on the live copy; `lar check`; restart. `lar alarm` shows `disarmed`, five closed doors and auto-arm on. `lar alarm arm away`; 60 s; `armed_away`; the "Armed away" push arrives; `lar alarm disarm`.
3. **The phones.** On each phone that should disarm (Jim's, and Stacy's if she wants it), open `http://<the Mac's IP>:8124/ui/alarm`, log in, and add it to the Home Screen (Safari → Share → Add to Home Screen). Arm home and disarm from Jim's phone. Restart Lar once (in a window): the phones are still logged in (D110).
4. **Turn the siren on** (on Jim's go, before the drill): `alarm_siren.yaml` `enabled: true`; restart.
5. **The full drill** (at the time and volume Jim picks; for a lower volume, the orchestrator sets the siren script's volume for the drill and puts it back after): Jim arms Away on the web page, goes out, waits for "Armed away", opens the front door; the entry push arrives; 60 s later the siren plays on all four HomePods and the priority-5 ntfy push names the front door; Jim disarms on the web page; every HomePod is silent within 3 s; the volumes are back; `lar history alarm_control_panel.security` shows `arming`, `armed_away`, `pending`, `triggered`, `disarmed`. **(Main plan exit: the arm/trigger/disarm drill.)**
6. **Home mode and tamper** (short, at the drill volume): arm Home; open the Master sliding door → triggered at once; disarm. Arm Home; take the Front door sensor's cover off → triggered; disarm; cover back.
7. **Restart drill:** arm Away; restart the service during the exit delay → still `arming` with the same deadline → `armed_away`. Then `lar alarm trigger --yes` (drill volume); restart → still `triggered`, the siren starts again; disarm.
8. **The first midnight:** `alarm_auto_arm.yaml` `enabled: true`; restart before 23:50. That night the alarm arms home at 00:00 (the quiet push) and disarms at 04:00. Next morning, `lar history alarm_control_panel.security` shows both, with `changed_by` "auto-arm" and "auto-disarm". One night, then done.
9. **Measure:** `cargo xtask idle --duration 10m --config "…/Lar"` (service stopped for the run, scratch ports), added to `BASELINE.md` against Phase 6's live number and §3's limits.
10. **Write back to the main plan** (revision 11): D94's phase numbers in §6 and the header; §4.6 done, with D94–D114 in short; §5.3 (the new `Ctx` methods); §5.4 and §5.5 (the alarm plugin); §5.6 (no new crates); §3's numbers; §2 (the alarm is on Lar); §10 (risks, with what was learned); §12 decision 4 closed.

**Rolling back:** move `alarm.yaml` and the `alarm_*.yaml` automations out and restart. Nothing else in the house changes.

---

## 12. Exit checklist

- [ ] Every agent card (F0, AT, WS, UI, MA, CL, AP, E) merged; tests, clippy and `cargo deny check` clean, with no change to `deny.toml`.
- [ ] E's three end-to-end tests pass locally, and CI is green.
- [ ] Wave 5: the full drill, home mode, tamper and the restart drill passed; the volumes came back.
- [ ] The phones stayed logged in across a restart.
- [ ] One real night: armed home at 00:00 and disarmed at 04:00 (or Jim waived it).
- [ ] Footprint with the real devices is in `BASELINE.md` and under §3's ceilings (or the baseline was raised with Jim's OK).
- [ ] `docs/alarm.md` exists.
- [ ] The main plan is updated (wave 5 step 10).

---

## 13. What Jim needs to provide

- **For L0:** done on 2026-11-14 (D114).
- **For wave 5:** logging in on each phone that should disarm, a time and a volume for the siren drill (the family warned), a sensor cover off and on, a normal night for the first auto-arm, and approval if the binary or memory grows past its limits.
- **Not needed:** any new account, any password or key typed by Claude.

---

## 14. Risks

| Risk | Mitigation |
|---|---|
| The alarm triggers falsely (a flaky sensor, a restart) | Quiet sensors never trigger (D102); restarts keep state and never invent an opening; the property tests' invariants; a drill of every path in wave 5 |
| Someone coming home after midnight sets off the siren | Jim chose instant (D114), so a late arrival disarms on the web page before opening a door; the auto-arm switch for nights with late arrivals; the web page on the Home Screen; `docs/alarm.md` explains it |
| A phone is logged out exactly when it must disarm | D110: sessions survive restarts and renew when used; wave 5 step 3 checks it |
| A break-in push arrives silently at night (ntfy has no Critical Alerts) | Jim accepts it (D114): the HomePod siren is the alarm inside the house; priority 5; Pushover is built and can be turned on later if Jim wants it |
| The alarm misses a real opening | Doors are re-read after every restart and on `Lagged`; an `unavailable` → `on` change counts as an opening; quiet sensors push while armed; tamper triggers |
| A door left open at midnight makes the house look armed but isn't | D100 bypasses only that door, watches it again once closed, and pushes at priority 4 |
| Midnight arms an empty house, or doesn't arm a full one | `binary_sensor.adult_home` decides; only `off` skips; unknown presence arms (D107); E's Test C covers each path |
| The 04:00 auto-disarm leaves the house open on a trip | It disarms only home and night modes, never away (D107) |
| A siren goes on for hours | `trigger_mins` and the siren script's 30-minute limit; disarm from the web page or the CLI |
| `lar.db` (mode 0644) leaks a usable web session | Only SHA-256 digests of session ids are stored (D110) |
| Memory goes over 20 MB (2.2 MB of headroom) | D113's targets; E and wave 5 measure; stop and decide with Jim |
| A Ctx change breaks other plugins | Default trait methods; F0 runs the whole workspace's tests; no other plugin changes |
| An agent arms the real alarm or makes a sound | D112; no card touches the live config |
| Parallel agents fill the disk (22 GB free) or the memory | Delete the stale caches first (§3.3); build without debug info; at most 4 agents; delete each target directory after merging |

---

## 15. Progress log

**2026-11-13:** drafted. Jim asked for the security system next. Read the main plan, the Phase 6 plan and the code the alarm builds on: the plugin API (no way to read or watch other entities), the core backend and supervisor, the automation triggers, the Z-Wave entities, the siren scripts, the web UI and CLI. Three scope questions to Jim were cut off when the app quit, so the draft used the recommended answers (Apple Home, Pushover, a reminder only).

**2026-11-14:** revision 2 with Jim's answers: web-page arming, ntfy only, auto-arm at 00:00 and disarm at 04:00, never when nobody is home. Apple Home moved to Phase 8; its design (seven cards, the mDNS responder, HAP pairing, `Ctx::call`, `lar.db` 0600) is kept in [phase-8-homekit-draft.md](phase-8-homekit-draft.md). Pushover dropped. Added the auto-arm switch (D106), the midnight and 04:00 rules (D107) and E's Test C. Found that web sessions live only in memory, so every restart logs the phones out; added WS (D110). Checked: `binary_sensor.adult_home` counts all three of Jim, Stacy and Halmi; the automation engine already has the conditions and `if`/`stop` steps the midnight rules need; `mock-deco` can move people home and away in tests. Eight agent cards; AT, WS and UI start beside F0. No code yet.

**2026-11-14 (revision 3):** Jim answered L0 (D114): home mode is instant with no 30 s delay for late arrivals; every door is watched in both modes; the leak and freeze sensors are not part of the alarm and leaks never sound the siren (this also closes the Phase 6 plan's L0 step 5); no phone settings for ntfy, since the siren is what matters; the siren drills wait until everything in this phase is implemented, and Jim picks their time and volume then. The config in §5.4 needs no change. L0 is done; wave 1 can start.

**2026-11-14 (waves 1–4):** Jim said to implement the plan with subagents. Freed 20 GB of old build caches (§3.3). All eight cards ran as Sonnet agents in their own worktrees and were reviewed and merged into main: AT, WS, UI and CL, then F0, MA, AP and E. Choices the agents or the orchestrator made beyond the cards: the web page and the CLI show times in the Mac's time zone (as the presence page does), and a refusal reaches them as the hub's existing bad-request error; a refused arm still saves and publishes `last_arm_failure` (the state stays the same); the machine keeps a private `force_arm` flag so a forced arm stays forced through the exit delay; plugin health is `Ok` without a text (the health type has none); automations have no top-level `enabled`, so `alarm_siren.yaml` and `alarm_auto_arm.yaml` carry `enabled: true` on each trigger, and wave 5 turns those off. Phase 6's guard test now lets only `alarm_siren.yaml` start the siren, and the older live-config end-to-end tests drop the alarm files. Whole workspace: fmt, clippy and `cargo deny check` clean; every test passes (1,640, 14 ignored as before). Footprint (Mac, `dev/ci-config`): binary 7,304,800 B (+3.29 %, over the 3 % ratchet; `lar_plugin_alarm` 96.9 KiB, inside D113's 100 KB), idle RSS p50 14.11 MB (+5.8 % against a baseline from before AirPlay; the alarm itself adds about 0.12 MB; under the 20 MB ceiling), startup 11 ms p50 on a quiet machine. `budgets.toml` is unchanged until Jim decides. Not pushed yet. No real alarm was armed and no sound played.

**2026-11-14 (wave 5, steps 1–2):** Jim raised the Mac baselines and the push went out (`f48a461`); CI didn't start because of a GitHub billing block on the account, so the Linux baselines wait. At 21:44 the service was upgraded (release build, `rm` then copy, `lar service install`) with `plugins/alarm.yaml` and the eight `alarm_*.yaml` automations, `alarm_siren` and `alarm_auto_arm` turned off on each trigger. Every plugin is up. `lar alarm arm away` → `arming` → `armed_away` 60 s later → the "Armed away" push ran → `lar alarm disarm`. The front door's state is `unknown` (no open or close since pairing on 2026-11-13), so the alarm lists it as not reporting and doesn't watch it until it opens or closes once. Next: the phones (step 3), then the drills at Jim's time and volume.

**2026-11-14 21:48:** Jim asked to auto-arm tonight with the siren on and to run the drill later ("We can still test it tomorrow too"). On the live copy, `alarm_siren` and `alarm_auto_arm` are back to `enabled: true` (now the same as the repo); `lar check` ok; service restarted. `alarm_auto_arm` next at 00:00, `alarm_auto_disarm` at 04:00; presence `on`. The front door still reads `unknown`, but a change from unknown to open counts as an opening (D101), so it triggers once armed.
