# Z-Wave sensors

Lar talks to a Z-Wave USB stick itself. No Z-Wave JS and no Home Assistant run. The `zwave` plugin turns the reports of the Ring door and leak sensors into entities, history and alerts.

## The port

The stick is a serial device. On the Mac mini it is `/dev/cu.usbserial-5A490391011`. The name includes the USB serial number, so it stays the same after the stick is unplugged and plugged in again. Set it as `port:` in `plugins/zwave.yaml`. Use the `cu.` name, not the `tty.` name.

Only one program can hold the port. While the Lar service runs the `zwave` plugin, `zwave-cli` says `busy`.

## The keys

Lar makes its own S2 security keys. The sensors are paired with these keys, so the old keys in Home Assistant are not needed.

```bash
zwave-cli keys --secrets "$HOME/Library/Application Support/Lar/secrets.yaml"
```

This command writes three random keys to `secrets.yaml` as `zwave_s2_access_control`, `zwave_s2_authenticated` and `zwave_s2_unauthenticated`. It never prints a key. It refuses to run if a `zwave_` key is already there. `plugins/zwave.yaml` refers to the keys with `!secret`.

**Back up `secrets.yaml` together with the NVM backup of the stick.** The stick remembers the sensors, and `secrets.yaml` holds the keys that let Lar read them. If you lose the keys, every sensor must be removed and paired again. A backup of only one of the two files is not enough.

## The backup

```bash
zwave-cli backup "$HOME/Library/Application Support/Lar/zwave-nvm-before.bin"
```

This command saves the whole memory of the stick to a file (mode 0600). Keep the file outside the repository, and copy it with `secrets.yaml` to a safe place. Make one backup before the first change and one after every pairing session. The stick is never erased by Lar.

## Pairing and removing a sensor

The plugin never pairs. Pairing and removal are done with `zwave-cli`, and `zwave-cli` needs the port. So the plugin must be stopped first:

1. Move `plugins/zwave.yaml` out of the config directory.
2. Restart the service. The other plugins keep working.
3. Remove the sensor from its old network, then pair it again:

   ```bash
   zwave-cli exclude
   zwave-cli include --secrets "$HOME/Library/Application Support/Lar/secrets.yaml"
   ```

   `include` asks for the 5-digit PIN printed on the sensor before it starts. Type it at the Mac, then press the button on the sensor. It prints the class of security it granted and the rest of the sensor's DSK, so you can compare it with the label.
4. Add or change the sensor in `nodes:` in `plugins/zwave.yaml`. Put the node id and the security class that `include` printed. If the sensor is a leak sensor, also add its entities to the two Z-Wave automations (`leak_alert.yaml` and `zwave_quiet_alert.yaml`).
5. Move `plugins/zwave.yaml` back and restart the service.

`zwave-cli info` lists the stick and all nodes in it. `zwave-cli watch --secrets FILE` prints every frame a sensor sends; use it to check a sensor after pairing.

## What you see

For a door sensor named "Front door": `binary_sensor.front_door` (`on` is open), `binary_sensor.front_door_tamper` and `sensor.front_door_battery`. A leak sensor named "Kitchen sink" has `binary_sensor.kitchen_sink_leak`, `binary_sensor.kitchen_sink_freeze`, the tamper sensor and the battery. `lar call zwave.nodes` shows the node table.

An entity becomes `unavailable` when its sensor was silent for `quiet_after_hours` (25 by default). All entities become `unavailable` when the stick has been unreachable for `outage_secs`. The plugin checks these rules once a minute.

If no sensor at all has been heard for `radio_silent_after_minutes` (120 by default), the stick's radio has probably stopped hearing, even though the stick still answers. Lar then sends the stick a soft reset, which restarts its Z-Wave chip and keeps the network, and opens it again. Every entity is `unavailable` and the plugin is down until any sensor speaks, so the monitor sends "Lar: zwave is down" after 10 minutes and "Lar: zwave recovered" when a sensor is heard. If no "recovered" message comes within about an hour, unplug the stick, wait 10 seconds and plug it back in (D125).

## Alerts

A leak or freeze sensor that turns `on` sends an ntfy push at priority 5 (`automations/leak_alert.yaml`). A sensor that is `unavailable` for 30 minutes sends one at priority 4 (`automations/zwave_quiet_alert.yaml`). Both automations list their entities by name, so update the lists when you change the nodes. Door sensors send nothing: that is for the alarm in a later phase.

## Tests and CI

- `crates/lar/tests/zwave_e2e.rs` runs the real `lar` binary against `mock-zwave` (a fake stick on a pseudo-terminal) with simulated sensors.
- The CI footprint job starts `mock-zwave --state dev/ci-config/mock-zwave.json --link /tmp/lar-ci-zwave --chatter 30`, so the footprint is measured with the plugin running.
- Tests that need the real stick are `#[ignore]`, end in `_live`, and read the port from `ZWAVE_PORT`.
