# The alarm: Lar's own burglar alarm

Lar has its own burglar alarm. It replaces Alarmo in Home Assistant. It watches the five door sensors. When a door opens while the alarm is armed, the HomePods play the siren and the phones get a push message. You arm and disarm by hand on the Lar web page, or with `lar alarm` in a terminal. On most nights the alarm arms itself at midnight and disarms itself at 04:00.

The `alarm` plugin is only the panel. It keeps the state, the delays and the list of doors, and it saves them so a restart changes nothing. It never makes a sound and never sends a push. The siren, the pushes and the midnight rules are automations in YAML (`automations/alarm_*.yaml`). You can read them and change them like any other automation.

## States

The panel is one entity, `alarm_control_panel.security`. It uses Home Assistant's state names.

| State | Meaning |
|---|---|
| `disarmed` | The alarm is off. |
| `arming` | The exit delay runs. Doors are ignored. |
| `armed_home`, `armed_away`, `armed_night` | The alarm is on in that mode. |
| `pending` | A door opened. The entry delay runs. Disarm now. |
| `triggered` | The alarm is going off. The siren plays. |

Jim's modes are `home` and `away`. Night mode is not configured.

## Modes and delays

| Mode | Exit delay | Entry delay | Use |
|---|---|---|---|
| `away` | 60 s | 60 s | Nobody is home, or you are going out. |
| `home` | none | none | The midnight auto-arm. A door that opens sets the alarm off at once. |

Every door is watched in both modes. Every door has its tamper switch watched too. A tamper (the sensor cover comes off) sets the alarm off at once in any armed state, during `arming` and during `pending`.

In `home` mode there is no entry delay. If someone comes home after midnight, they must disarm on the web page before they open a door. Or turn auto-arm off for that night (see below).

## What sets the alarm off

- **A door opens** (from closed or unavailable to open) while the alarm is armed. In `away` mode the entry delay starts first (`pending`), and the siren starts when it ends. In `home` mode the alarm triggers at once.
- **A tamper** switch turns on, in any armed state.
- **`lar alarm trigger --yes`** (a panic button). It triggers from every state, including `disarmed`.

During `pending`, other doors change nothing. During `arming`, door changes are ignored.

The alarm stays `triggered` for `trigger_mins` (30 minutes). Then it goes back to the armed mode it was in. A panic from `disarmed` goes back to `disarmed`. The HomePods stop at that time too.

## A door that is open when the alarm arms

The alarm arms anyway. The open door is skipped until it closes. Then it is watched like the others. A push at priority 4 names the door, so someone closes it. The panel's `bypassed` attribute lists the skipped doors.

With `open_sensors: refuse` in the config, arming fails instead and names the open doors. `lar alarm arm away --force` arms anyway. Jim's config uses `bypass`, because the midnight auto-arm has nobody to ask.

## A door that does not report

A door that is `unavailable`, `unknown` or missing never sets the alarm off. A dead battery at 3 AM must not sound the siren. It is listed in the panel's `unavailable_sensors` attribute, the plugin's health becomes `Degraded` and names it, and a push at priority 4 says so when this happens while the alarm is armed.

## Restarts

The whole panel (state, mode, deadline, skipped doors, who set it off) is saved on every change. A restart never disarms.

- A restart during the exit delay keeps the same end time. If the delay ended while Lar was down, the alarm is armed.
- A restart while `triggered` keeps the alarm triggered, and the siren starts again (the `alarm_siren` automation has a start trigger for this). No second push goes out.
- If an entry delay ended less than `trigger_mins` ago, the alarm is `triggered` when Lar starts. If it ended longer ago, the alarm goes back to armed with `last_event: missed_entry`, and a push says so.
- Web sessions are kept in the database for 90 days. A restart does not log the phones out.

## The auto-arm switch, midnight and 04:00

`switch.security_auto_arm` is `on` at first start and keeps its value across restarts. The web page and `lar alarm auto-arm off` change it. The switch only stores the choice; the midnight automation reads it.

**At 00:00** (`alarm_auto_arm.yaml`), only if the panel is `disarmed`:

| Condition | Result |
|---|---|
| The switch is `off` | No arm. A quiet push (priority 2): "Auto-arm is off, so the alarm stays off tonight." |
| `binary_sensor.adult_home` is `off` (nobody home) | No arm. A push (priority 3): "Nobody is home, so the alarm was not armed." |
| Anything else, including presence `unknown` or `unavailable` | Arms in home mode, with `changed_by: auto-arm`, and a quiet push. |

If the Deco cannot say who is home, the alarm arms. It fails toward protecting the house.

**At 04:00** (`alarm_auto_disarm.yaml`): disarms only from `armed_home` or `armed_night`. It never touches `armed_away`, `pending` or `triggered`. A house armed for a trip stays armed, and a real alarm keeps going.

When the last adult leaves and the alarm is off, a reminder push is sent (`alarm_reminder.yaml`). Lar never arms away by itself.

## The pushes

All pushes go through ntfy. ntfy's iPhone app cannot send Critical Alerts, so a push may arrive silently in silent mode or a Focus. The siren is the alarm inside the house. The push matters most when nobody is home.

| Automation | When | Priority |
|---|---|---|
| `alarm_siren` | The alarm is triggered: "Intruder: Front door" (or "Tamper: ...", "panic button"), the time and the open doors | 5 |
| `alarm_entry` | The entry delay starts: "Front door opened. Disarm within 60 s." | 4 |
| `alarm_armed` | The alarm is armed: "Armed home (auto-arm)". Louder and naming the door when one is skipped | 2, or 4 |
| `alarm_stop` | Disarmed ("Alarm disarmed by web UI"), or the siren stopped after the trigger time | 3 |
| `alarm_problems` | An arm failed, a door stopped reporting while armed, or an entry delay was missed | 4 |
| `alarm_auto_arm` | Midnight, auto-arm off or nobody home | 2 or 3 |
| `alarm_reminder` | Everyone left and the alarm is off | 3 |

`alarm_siren` and `alarm_stop` call `script.homepod_siren` and `script.homepod_siren_stop`, which play the intruder clip on the four HomePods at full volume. See [airplay.md](airplay.md).

To turn the siren off for a drill, set `enabled: false` on both triggers of `alarm_siren.yaml`. To turn off the midnight auto-arm, set `enabled: false` on the trigger of `alarm_auto_arm.yaml`.

## The web page

Open `http://<the Mac's address>:8124/ui/alarm` on a phone on the home Wi-Fi. Sign in with the Lar web password. The page shows:

- the state in large text, and when a delay ends;
- a large **Disarm** button at the top whenever the alarm is not `disarmed`;
- one button for each mode (Arm home, Arm away);
- the open, skipped and not-reporting doors;
- the auto-arm switch.

The page reloads itself every 5 s while the alarm is `arming`, `pending` or `triggered`. It needs no JavaScript.

**To put it on the Home Screen:** in Safari, open the page, tap the Share button, then *Add to Home Screen*. Then one tap opens the alarm page.

## The command line

```
lar alarm                       # state, mode, end of the delay, open doors, auto-arm
lar alarm arm home|away|night   # add --force to arm with an open door when the policy is refuse
lar alarm disarm
lar alarm trigger --yes         # sounds the siren; refuses without --yes
lar alarm auto-arm on|off
```

A refusal exits with status 1 and prints the reason. `changed_by` is "lar CLI". `lar history alarm_control_panel.security` shows the past states.

## The config

`plugins/alarm.yaml` in the config directory. The live file is `dev/live-config/plugins/alarm.yaml`.

```yaml
name: Security
modes:
  away: {exit_delay_secs: 60, entry_delay_secs: 60}
  home: {}
trigger_mins: 30
open_sensors: bypass            # or refuse
sensors:
  - {entity: binary_sensor.front_door, tamper: binary_sensor.front_door_tamper}
  # modes: [away] watches the door in that mode only; instant: true skips the entry delay
```

`lar check` validates the file. If you rename a door in `zwave.yaml`, change this list as well.

## Drills

No drill sounds the real siren without Jim. The end-to-end test (`crates/lar/tests/alarm_e2e.rs`) runs the real binary against fake door sensors, a fake speaker and a fake ntfy server. It covers arming, the entry delay, the siren, the restart, the trigger time and the midnight rules, and nothing makes a sound.

The live drill, with Jim, after everything is live:

1. Arm away on the phone. The 60 s exit delay runs.
2. Open the front door. A push says "Disarm within 60 s."
3. Wait 60 s. The siren plays on all four HomePods, and a priority 5 push names the door.
4. Disarm on the web page. Every HomePod is silent within 3 s.

Jim picks the time and the volume.
