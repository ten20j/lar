# AirPlay: Lar plays sound on the HomePods

Lar has its own AirPlay sender. It plays a WAV clip on one or more HomePods, at a set volume, once or over and over, and it stops on command. No Home Assistant, no pyatv and no Python run. The `airplay` plugin makes one `media_player` entity for each speaker. `airplay-cli` does the same things from a terminal, without the Lar service.

Lar only plays to HomePods it can pair with **without a PIN** (HomeKit "transient" pairing). The streaming path is the one pyatv uses: plain 16-bit PCM at 44.1 kHz, encrypted with a random key for each stream. There is no ALAC or AAC encoder, no FairPlay and no PTP.

## The Home app setting

On the iPhone, open the Home app, then Home Settings, then Speakers & TV, then *Allow Speaker & TV Access*. Choose "Everyone" or "Anyone on the Same Network", with no password. If the setting is "Only people sharing this home", Lar cannot pair, and `airplay-cli info` shows `acl=1`. Jim's HomePods show `acl=0`, so they already allow it.

## The config

`plugins/airplay.yaml` in the config directory:

```yaml
speakers:
  - name: Kitchen            # the AirPlay name, as `airplay-cli discover` shows it
  - name: Living Room
  - name: Master
    volume: 0.6              # optional: this speaker's default volume
  - name: Master Bath
    host: 192.168.68.83      # optional: skips discovery for addressing ("host" or "host:port")
media_dir: media             # relative to the config directory
default_volume: 0.5
max_duration_mins: 30
rediscover_mins: 10          # 0 = only at start-up
```

Each speaker becomes `media_player.<name>` with the name in lower case and underscores: `media_player.master_bath`. Names must be unique, and so must their lower-case forms. Between 1 and 16 speakers are allowed.

Lar finds the addresses with a one-shot mDNS query at start-up and every `rediscover_mins`. A speaker with `host:` is addressed through that host. If discovery does not work (for example under the launchd service, because of the macOS Local Network permission), put `host:` on the speakers. Then discovery is not needed to play.

The live config is in `dev/live-config/plugins/airplay.yaml`. CI uses `dev/ci-config/plugins/airplay.yaml` with a fake speaker.

## Entities

Each `media_player` is `idle`, `playing` or `unavailable`. The attributes are `volume_level`, `model`, `os_version`, `source_version`, `address` and, while a clip plays, `media_content_id`. After a failure, `last_error` says why.

The plugin's health turns `Degraded` and names the failing speaker when some speakers do not work. It turns `Down` only when none works.

## Actions

All actions use Home Assistant's shape, so HA-style YAML works. `media_content_type` and `announce` are accepted and ignored.

| Action | Aimed at | Data |
|---|---|---|
| `media_player.play_media` | speakers | `media_content_id` (required), `volume` 0–1, `repeat`, `max_duration` |
| `media_player.media_stop` | speakers | none |
| `media_player.volume_set` | speakers | `volume_level` 0–1 |
| `airplay.self_test` | none, or `entity_id` | `deep` (true or false) |
| `airplay.discover` | none | none |

`media_content_id` is a WAV file inside the media folder (`intruder.wav`, or `sub/dir/clip.wav`), or one of two built-in clips: `builtin:tone` (440 Hz, 2 s) and `builtin:silence` (1 s). An absolute path or a `..` is refused.

`repeat` is `once` (the default), a number of times, or `forever`. `max_duration` is in seconds. Its default and its limit are `max_duration_mins`. A repeating play with no limit still ends after 30 minutes.

`play_media` returns when every target has started or failed, after at most 10 seconds. The audio keeps playing in the background. The answer lists `started` and `failed` (with a reason for each failed speaker). A new play on a speaker that is already playing replaces the old one. If the speaker answers "busy", Lar tries 3 times, 1 second apart. During a repeating play, a dropped connection comes back after 1 second (then 2, 4, up to 30) and the clip starts again, until `media_stop` or `max_duration`.

Examples with the CLI of the service:

```bash
# A quiet tone on two speakers.
lar call media_player.play_media --target media_player.kitchen --target media_player.master \
  --data '{"media_content_id": "builtin:tone", "volume": 0.2}'

# The siren script, then its stop script.
lar call script.homepod_siren
lar call script.homepod_siren_stop

# Silence one speaker.
lar call media_player.media_stop --target media_player.kitchen

# Change the volume while it plays. On an idle speaker this only stores the level for its next play.
lar call media_player.volume_set --target media_player.kitchen --data '{"volume_level": 0.3}'

# Check every speaker without a sound.
lar call airplay.self_test
```

In YAML:

```yaml
- action: media_player.play_media
  target:
    entity_id: media_player.kitchen
  data:
    media_content_id: hello.wav
    volume: 0.4
```

### Volume

A volume from 0.0 to 1.0 maps linearly onto −30 to 0 dB. 0.0 is mute. **After a play, Lar sets the speaker back to the volume it had before the play**, then ends the session. So the next song on the HomePod does not start at siren volume.

### Stopping

`media_stop`, `max_duration` and a service shutdown all send FLUSH, restore the volume and send TEARDOWN, and give up after 2 seconds. If Lar dies in the middle of a clip, the HomePods go silent on their own when their buffer (about 1.5 seconds) runs out.

## Media files

A WAV file must be 16-bit PCM, mono or stereo, 44,100 Hz, at most 120 seconds. Mono plays on both channels. Lar reads the whole clip into memory when a play starts (about 8 MB for the 45-second intruder clip) and frees it when the play ends. Convert everything else once, outside Lar.

macOS (`afconvert`):

```bash
afconvert -f WAVE -d LEI16@44100 -c 2 intruder.mp3 intruder.wav
```

Linux (`ffmpeg`):

```bash
ffmpeg -i intruder.mp3 -ar 44100 -ac 2 -c:a pcm_s16le intruder.wav
```

Speech (macOS `say`):

```bash
say -o hello.wav --data-format=LEI16@44100 "Intruder alert"
```

Put the files in `<config dir>/media/`. The live folder is `~/Library/Application Support/Lar/media/`. The WAV files are not in git (`dev/live-config/media/README.md` says how to make them).

## The siren scripts

`scripts/homepod_siren.yaml` plays `intruder.wav`, looping, at volume 1.0, on the HomePods, for at most 30 minutes. `scripts/homepod_siren_stop.yaml` silences them. **No automation starts the siren.** The alarm of Phase 9 will call it. Until then it runs only when a person calls it, for a drill.

## The self-test

`airplay.self_test` has two levels:

- **Light** (the default) connects, reads `GET /info`, pairs, and reads `GET /info` again over the encrypted connection. It makes no sound and does not interrupt anything that is playing.
- **Deep** (`deep: true`) also plays 1 second of muted silence through the whole streaming path. This interrupts whatever the speaker was playing, so use it by hand.

The answer has `ok` (the speakers that passed), `failed` (speaker and reason) and `reports` (model, software version and timings).

`automations/airplay_self_test.yaml` runs the light test every night at 03:30. If a speaker fails, or the test cannot run at all, it sends an ntfy push at priority 4 that names the speaker and the reason. An Apple update can break AirPlay at any time. This check finds that out before a real alarm needs it.

## `airplay-cli`

`airplay-cli` works without the Lar service, but the Lar service must not be playing to the same speaker at the same time.

```
airplay-cli discover [--timeout 3s]
airplay-cli info <SPEAKER>                    plain /info, pairing, encrypted /info; decoded features
airplay-cli test <SPEAKER>... [--deep]        the self-test
airplay-cli tone <SPEAKER>... [--hz 440] [--seconds 2] [--volume 0.2]
airplay-cli play <SPEAKER>... --file FILE.wav [--volume V] [--repeat once|N|forever] [--max-duration 30s]
global: --capture FILE   -v
```

`SPEAKER` is a discovered name (any case) or `host[:port]`. Ctrl-C stops a play cleanly (FLUSH, volume restore, TEARDOWN). The exit status is 0 on success and 1 if any speaker failed. A tone is quiet by default (volume 0.2). `--capture FILE` writes every RTSP request and response of the run to a file, without keys, for bug reports.

## Troubleshooting

- **Pairing refused.** Check the Home app setting above. A speaker that needs a PIN or a password, or that only allows the home's members (`acl=1`), is refused with a reason that names the cause. `airplay-cli info <speaker>` shows the flags.
- **Speaker not found.** The mDNS query went unanswered, or macOS blocked it. Run `airplay-cli discover` from a terminal. If that works but the service does not find the speaker, set `host:` for it in `plugins/airplay.yaml`.
- **Busy speaker.** A speaker that is in use may answer "busy". Lar tries 3 times, then reports the speaker in `failed`. What a HomePod does when Lar starts while it plays music from an iPhone is recorded in the table below once it is tested.
- **Stereo pairs and groups are not supported.** A HomePod in a stereo pair breaks this kind of streaming, as pyatv users report. Play to a single, unpaired HomePod.
- **Loud noise instead of a clip.** The byte order of the samples is wrong. This is one constant (`PCM_BIG_ENDIAN` in `lar-airplay`). Report it. Start tests with `airplay-cli tone … --volume 0.15`.
- **Silence, and `last_error` set.** `lar states media_player.kitchen --attributes` shows `last_error`. Run `airplay-cli -v --capture session.txt test Kitchen` to see the conversation with the speaker.

## Compatibility

What has been tried. "Sound" means a real clip was heard. L1 is the first listening session with Jim.

| Speaker | Model | Software | Silent pairing check | Light self-test (pair time) | Sound | Date |
|---|---|---|---|---|---|---|
| Kitchen (192.168.68.79) | AudioAccessory5,1 (HomePod mini) | osvers 27.2, srcvers 1005.13.2 | pass | pass (143–200 ms) | pending | 2026-11-12 |
| Living Room (192.168.68.68) | AudioAccessory1,1 (HomePod, 1st generation) | osvers 27.2, srcvers 1005.13.2 | pass | pass (143–200 ms) | pending | 2026-11-12 |
| Master (192.168.68.87) | AudioAccessory5,1 (HomePod mini) | osvers 27.2, srcvers 1005.13.2 | pass | pass (143–200 ms) | pending | 2026-11-12 |
| Master Bath (192.168.68.83) | AudioAccessory5,1 (HomePod mini) | osvers 27.2, srcvers 1005.13.2 | pass | pass (143–200 ms) | pending | 2026-11-12 |

The pair time is the range over all four speakers. All four passed on the first try, through Lar's own code, with no sound. Not yet known (L1 and the go-live check them): what a HomePod does when Lar starts while it plays music from an iPhone, whether it keeps the siren's volume after the session ends, and whether status flag bit 17 shows an active session.

## Tests and CI

- `crates/lar/tests/airplay_e2e.rs` runs the real `lar` binary against three `mock-airplay` speakers: play and stop, the siren scripts with a dropped connection, the self-test push, and a SIGTERM in the middle of a play.
- `mock-airplay` is a fake HomePod (`mock-airplay --name Kitchen --port 18700 --fault drop-after=50`). The CI footprint job starts one, so the footprint is measured with the plugin running.
- A test that needs a real speaker is `#[ignore]`, ends in `_live`, and reads `AIRPLAY_HOST`. Tests that play audio on a real speaker are never run by an agent: only by a person who is standing near it.
