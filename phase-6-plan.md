# Lar Phase 6: implementation plan (Project A: AirPlay to the HomePods)

*Companion to [rust-home-hub-plan.md](rust-home-hub-plan.md) (revision 9, "the main plan"; the write-backs of Phases 4 and 5 are still open) and the Phase 1–5 plans, whose code this builds on. Covers Project A (main plan §7.2), moved forward from Phase 9 to Phase 6 at Jim's request. Drafted 2026-11-12. The work is cut into small, parallel chunks, and a Sonnet subagent can finish each one on its own. Status: drafted; no code yet. See §17.*

---

## 1. What Phase 6 delivers

Jim, 2026-11-12: *"Let's plan project A as phase 6."*

In one line: Lar gets its own AirPlay sender in Rust. It plays a WAV clip on one or more HomePods, at a set volume, once or over and over, and it stops on command. No Home Assistant, no pyatv and no Python run.

**Why now:**
- The HomePod siren (the alarm, now Phase 9) and the "has finished" announcements (Phase 10) both need it. Since the HA VM went down on 2026-11-09, nothing in the house can play a sound on the HomePods.
- AirPlay is the riskiest piece of the roadmap, because Apple doesn't document it. Building it early shows whether it works on Jim's speakers before anything depends on it.
- It needs nothing from Jim's accounts and no new hardware. Today's probe (§2.1) shows that all four HomePods accept the kind of pairing that needs no PIN.

**What it does not do yet:** there is no alarm to trigger the siren (Phase 9), and no text-to-speech (Phase 10). Phase 6 ends with a siren script and a drill.

### 1.1 What "done" means

- `airplay-cli discover` lists the four HomePods with their model and software version (main plan milestone A0).
- A silent pairing check passes on all four HomePods: Lar pairs, encrypts the connection and reads the speaker's info (A1). No sound plays.
- A tone and the intruder clip play on the Kitchen HomePod. Jim hears clean sound, and a low and a higher volume sound different (A2).
- **The siren drill, through the Lar service:** the intruder clip, looping, starts on the HomePods Jim picks (three or four) within 5 seconds, and `media_player.media_stop` silences all of them within 3 seconds (A3).
- After the drill, each HomePod is back at the volume it had before.
- Stopping the service in the middle of a clip silences every HomePod within 3 seconds. After a restart, the next play works.
- The daily self-test runs as an automation, and a forced failure sends an ntfy push.
- Lar's footprint is measured. It is inside main plan §3 (≤ 3 MB extra idle memory for the AirPlay sender) and the per-PR ratchet, or the baseline is raised as a visible decision.
- `docs/airplay.md` has a compatibility table: model, software version, result, date.
- **No week-long watching** (Jim's rule since Phase 3). The phase closes once the one-time checks in §14 pass.

### 1.2 Decisions this plan makes

Numbering continues from the Phase 5 plan's D58–D76. Wave 6 writes them back into the main plan.

| # | Decision | Why |
|---|---|---|
| D77 | **Roadmap.** Project A moves from Phase 9 to Phase 6, with milestones A0–A3. Comfort + HomeKit (with the LG ThinQ and Pushover go-live) becomes Phase 7, the public alpha Phase 8, security Phase 9. Announcements stay Phase 10. Phase 5's open work (pairing the last five sensors) carries on in parallel. | Jim's call (2026-11-12). Nothing in Phase 6 depends on Phase 5's leftovers, and no card touches the Z-Wave code. |
| D78 | **Crates.** `crates/lar-hap`: the HomeKit pieces both projects share (TLV8, SRP-6a for both sides, HKDF, ChaCha20-Poly1305 framing, transient pair-setup). It starts now with what AirPlay needs; Phase 7's HomeKit bridge adds the accessory side. `crates/lar-airplay`: the sender, a library with no `lar-*` dependency and no `serde`. `tools/airplay-cli`: a standalone binary. `plugins/airplay`: the thin Lar adapter (domain `airplay`). `tools/mock-airplay`: a fake HomePod for tests and CI. Phase 10's `announcer` builds on the plugin later. | The main plan's split: each flagship crate is useful without Lar (§9). The main plan had Project A reuse `lar-hap`; now Project A comes first, so it creates `lar-hap`. |
| D79 | **The protocol path is pyatv's** (§2.2): transient pair-setup with PIN 3939 → the connection is encrypted with the Control keys → `SETUP` with NTP timing → event channel → `SETUP` of one stream of type 96 ("realtime"), `ct` 1 (plain PCM), `audioFormat` 0x800 (44.1 kHz, 16-bit, stereo), 352 frames per packet → `RECORD` → RTP over UDP, each packet encrypted with ChaCha20-Poly1305 under a random 32-byte stream key → `POST /feedback` every 2 s → `FLUSH` and `TEARDOWN`. **PCM goes big-endian** (pyatv swaps the bytes; L1's first tone confirms it by ear). No ALAC or AAC encoder, no FairPlay, no PTP, no buffered audio (stream type 103). | pyatv (MIT) streams to HomePods this way today, and Home Assistant users still rely on it in 2026. Plain PCM needs no encoder. The Kitchen HomePod lists PCM 44.1 kHz/16/2 for real-time streams (§2.1). |
| D80 | **Which speakers.** Lar plays only to a speaker whose TXT record shows AirPlay 2 (feature bit 38 or 48) and transient pairing (bit 43 or 48), and no PIN, password or legacy pairing (status flags 0x8, 0x80, 0x200 clear), and that isn't limited to the home's members (`acl` not 1). Any other speaker is refused with a reason that names the cause. Tested on HomePods only; the Apple TV, Macs and third-party receivers may work but are out of scope (main plan milestone A4). | These are pyatv's rules (`airplay/utils.py`, `airplay/auth/__init__.py`). A clear reason beats a pairing error. |
| D81 | **Crypto.** SHA-512, HKDF-SHA-512, ChaCha20-Poly1305 and random bytes come from `ring`, already in the binary through `rustls`. SRP-6a's 3,072-bit math uses `crypto-bigint` 0.7, already in the binary through `rsa` (Deco). SRP is written by hand (about 200 lines) and checked against the HomeKit specification's test vectors, as copied in fast-srp (MIT). The math runs on `spawn_blocking`. **A pairing that fails on a proof mismatch is retried once with fresh random numbers.** | The `srp` crate is only at 0.7.0-rc.3. Implementations differ on whether a value with a leading zero byte is padded (about 1 time in 256); one retry with new randomness hides that difference whichever way Apple does it. |
| D82 | **No new external crates.** The binary plist codec (the subset AirPlay uses), the RTSP/HTTP codec, the mDNS query and the WAV reader are written by hand. **Size target: at most 200 KB of release binary** for `lar-hap`, `lar-airplay` and the plugin together (about 3 %, the ratchet). | `symphonia` is MPL-2.0, which `deny.toml` rejects (as `serialport` was in Phase 5). The `plist` crate pulls in `quick-xml`, `time`, `indexmap` and `base64`. `mdns-sd` runs its own background thread all the time. |
| D83 | **Audio input: WAV only.** 16-bit PCM, mono or stereo, 44,100 Hz, at most 120 s; mono plays on both channels. Two built-in clips need no file: `builtin:tone` (440 Hz, 2 s) and `builtin:silence` (1 s). Anything else is converted once, outside Lar; the error message and `docs/airplay.md` give the `afconvert` (macOS) and `ffmpeg` (Linux) commands. The whole clip is read into memory when a play starts (on `spawn_blocking`) and dropped when the play ends: the intruder clip uses 8 MB while it plays and nothing at idle. | No decoder means no size and no license problem. Resampling and MP3 can come later as an optional feature if someone needs them. The main plan's "buffers are freed after each announcement". |
| D84 | **Discovery is a one-shot mDNS query.** Lar sends a PTR query for `_airplay._tcp.local` from an ordinary UDP port to 224.0.0.251:5353 three times (at 0, 0.5 and 1.5 s) and listens for 2.5 s. Each device answers by unicast with its PTR, SRV, TXT and A records ("legacy unicast", RFC 6762 §6.7). This runs at start-up and every `rediscover_mins` (default 10). No daemon, no bind to port 5353, IPv4 only. A speaker with `host:` in the config is addressed through that host and needs no discovery. | Today's probe (§2.1) got a unicast answer from every AirPlay device, but one try missed the Living Room HomePod, hence three sends. |
| D85 | **Entities and actions use Home Assistant's shape.** One `media_player.<slug>` per configured speaker: `idle`, `playing` or `unavailable`, with `volume_level`, `model`, `os_version`, `source_version`, `address` and, while playing, `media_content_id` and `last_error`. Actions: `media_player.play_media` (aimed at speakers) with `media_content_id` (a WAV file under `<config dir>/media/`, or a built-in), `volume` (0–1), `repeat` (`once`, a count, or `forever`) and `max_duration` (seconds; default and limit `max_duration_mins`, 30 minutes, the siren time HA's Alarmo used). It returns once every target has started or failed (at most 10 s), and the audio keeps playing in the background. `media_player.media_stop` and `media_player.volume_set` are aimed at speakers too. `airplay.self_test` and `airplay.discover` are plain actions. `media_content_type` and `announce` are accepted and ignored, so HA-style YAML works unchanged. | Familiar YAML (main plan §5.2). An alarm automation must not wait 30 minutes for an action to return. |
| D86 | **Many speakers at once.** Each target gets its own session; nothing synchronizes them (an alarm doesn't need it). A target that answers "busy" (RTSP 453) is tried 3 times, 1 s apart. Any other start failure is reported in the action's `failed` list. During a repeating play, a dropped session reconnects after 1 s, doubling to 30 s, and starts the clip over, until `media_stop` or `max_duration`. A new play on a speaker that is already playing replaces the old one. | A siren must keep going through a Wi-Fi hiccup, and a later announcement must win over an earlier one. |
| D87 | **Volume.** 0.0–1.0 maps linearly onto −30…0 dB; 0.0 is −144 dB (mute), as in pyatv. Lar sends it with `SET_PARAMETER` right after `RECORD`, and again when `volume_set` arrives during a play. When a speaker is idle, `volume_set` only stores the level for its next play (in `kv`). **After a play, Lar sets the speaker back to the volume it had before** (`initialVolume` from `GET /info`), then tears the session down. L1 checks whether HomePods keep the siren's volume afterwards; if they don't, the restore step goes. | Without the restore, the next song after a siren drill could play at full volume. |
| D88 | **Stopping.** `media_stop`, `max_duration` and service shutdown all send `FLUSH`, the volume restore and `TEARDOWN`, and give up after 2 s. If Lar dies in the middle of a clip, the HomePods go silent by themselves once their buffer (about 1.5 s) runs out. | A stop must work even when a speaker misbehaves. Going silent on its own is the safe failure for a loud siren; the critical push stays the alarm's main channel (main plan §10). |
| D89 | **Self-test.** `airplay.self_test` has two levels. *Light* (the default) connects, reads `GET /info`, pairs, and reads `GET /info` again over the encrypted connection. It makes no sound and doesn't interrupt anything playing. *Deep* also plays 1 s of muted silence through the whole streaming path, which interrupts whatever the speaker was playing. A daily automation at 03:30 runs the light test and sends an ntfy push at priority 4 if a speaker fails. The plugin's health turns `Degraded` and names the failing speaker; it turns `Down` only when no speaker works. | Apple can break AirPlay with any software update (main plan §10). A nightly silent check finds that out before a real alarm does, without waking anyone. |
| D90 | **Who Lar says it is, and secrets.** In `SETUP`, Lar sends pyatv's sender fields (model, OS version and so on), with the name "Lar" and a random `deviceID` in locally administered MAC form, saved in `kv` so it stays the same. The SRP private values, the session key, every derived key and the stream key never appear in logs, errors, `Debug` output or test snapshots. PIN 3939 is public and not a secret. | pyatv's values are known to work; L1 can try others later. |
| D91 | **Timing and pacing.** Lar answers the speaker's NTP timing requests on its own timing port, sends a sync packet every second on the control port, and uses pyatv's latency of 66,150 frames (1.5 s). RTP timestamps start at that latency. Audio packets go out at real-time pace in batches of 3 (about 24 ms), at most 32 per wake-up after a stall. A retransmit request is answered by rebuilding the packet from the clip, so Lar keeps no backlog of sent packets (pyatv keeps 1,000, about 1.4 MB per speaker). | Fewer wake-ups and less memory than pyatv, with the same packets on the wire. |
| D92 | **No new trigger plays a sound in Phase 6.** Phase 6 adds `scripts/homepod_siren.yaml` (the intruder clip, looping, on Jim's chosen HomePods, volume 1.0, 30 minutes) and `scripts/homepod_siren_stop.yaml`, used by the drill and later by Phase 9's alarm. Whether the leak alert (Phase 5, D73) should also sound the siren once the leak sensors are live is Jim's choice (§6, L0 step 5). | Sound in the house is Jim's decision, not a side effect of a code change. |
| D93 | **No agent ever makes a sound.** Tests that need a real speaker are `#[ignore]`, named `*_live`, and read `AIRPLAY_HOST`. The silent ones (pairing, `GET /info`, light self-test) may be run by the orchestrator at any time. Tests that play audio run only in L1 and wave 6, with Jim present. | A HomePod playing a tone at 3 AM would not be welcome. |

### 1.3 Out of scope

Buffered audio (stream type 103), PTP timing, AirPlay 1 with RSA, FairPlay, ALAC or AAC encoding, MP3/FLAC decoding, resampling, the Apple TV and other non-HomePod receivers, stereo pairs and HomePod groups, synchronized multi-room audio, metadata and artwork, remote control of the speaker, HomeKit pairing with a PIN, password-protected speakers, resuming the music that a clip interrupted, text-to-speech (Phase 10), the alarm (Phase 9), IPv6 and Windows.

---

## 2. Findings (2026-11-12)

### 2.1 The speakers, seen from the Mac

All read-only, from Claude's shell (`dns-sd -B` and `-L`, one `curl` of the public `GET /info`, a one-shot mDNS query):

| Speaker | Model | Hardware | Address (2026-11-12) |
|---|---|---|---|
| Kitchen | AudioAccessory5,1 | HomePod mini | 192.168.68.79 |
| Living Room | AudioAccessory1,1 | HomePod (1st generation) | 192.168.68.68 |
| Master | AudioAccessory5,1 | HomePod mini | 192.168.68.87 |
| Master Bath | AudioAccessory5,1 | HomePod mini | 192.168.68.83 |
| TV | AppleTV14,1 | Apple TV 4K (3rd generation) | 192.168.68.70 (out of scope) |

- All four HomePods: `srcvers=1005.13.2`, `osvers=27.2`, port 7000, `features=0x4A7FCA00,0x3C356BD0` (= 4,338,492,358,388,599,296), with bits 9 (audio), 38, 40, 41, 43, 46 and 48 set. **So they support AirPlay 2 and transient pairing (D80).** `flags=0x80404` (bits 2, 10 and 19): no PIN, no password, no legacy pairing. `acl=0`. Each HomePod has its own group id, so none is in a stereo pair (a stereo pair breaks pyatv's streaming, per HA community reports in 2026).
- `GET /info` on the Kitchen HomePod answers without pairing: a 2,012-byte binary plist with `model`, `osBuildVersion` 24K122, `statusFlags` 525316 (= 0x80404), **`initialVolume` −10.03 dB** (its current volume, used by D87), and `supportedFormats.audioStream` = 21,235,712 = 0x1440800, which **includes 0x800, PCM 44.1 kHz/16-bit/stereo** (D79).
- **One-shot mDNS works** (D84): a PTR query sent from an ordinary port got a unicast answer from every AirPlay device within 0.12 s, the Mac mini included (on both its interfaces). An earlier try got no answer from the Living Room HomePod, most likely a lost packet, so Lar sends the query three times.
- **A1 passed (2026-11-12, silent):** Lar's own code (`pair_live`) connected, read the plain `GET /info`, paired transiently (162–195 ms) and read `GET /info` again over the encrypted connection on all four HomePods (Kitchen .79, Living Room .68, Master .87, Master Bath .83), first try each, no retry. So the light self-test works.
- Not yet known, for L1: whether status flag bit 17 shows an active session while a HomePod plays; what a HomePod does when Lar starts while it plays music from an iPhone (takes over, or answers "busy"); whether it keeps the siren's volume after the session ends (D87).

### 2.2 How a non-Apple sender plays to a HomePod

From pyatv (MIT, commit `b277a4c8222e`, 2026-06-19). Every step below names the file. The paths are under `pyatv/` in that commit.

1. **Pick the protocol and the pairing** (`protocols/airplay/utils.py`, `protocols/airplay/auth/__init__.py`): AirPlay 2 when feature bit 38 or 48 is set; transient credentials when bit 43 or 48 is set; pairing is mandatory (and unsupported here) when flags 0x8 or 0x200 are set; `acl=1` disables pairing.
2. **Open TCP to port 7000** and read `GET /info` in plain text (`protocols/raop/stream_client.py`, `initialize`; `support/rtsp.py`, `info`).
3. **Transient pair-setup** (`protocols/airplay/auth/hap_transient.py`): `POST /pair-pin-start`, then `POST /pair-setup` with TLV8 {Method 0, State 1, Flags 0x10}; the reply carries the salt and the device's SRP public key B. SRP-6a with username `Pair-Setup`, password `3939`, the 3,072-bit group of RFC 5054 and SHA-512 (`auth/hap_srp.py`, `step1`/`step2`). Then `POST /pair-setup` with {State 3, PublicKey A, Proof M1}. There is no M5/M6. The headers on these requests are `User-Agent: AirPlay/320.20`, `X-Apple-HKP: 4` and `Content-Type: application/octet-stream`, over HTTP/1.1.
4. **Encrypt the connection** (`protocols/airplay/auth/__init__.py`, `verify_connection`; `auth/hap_session.py`): keys = HKDF-SHA-512 of the SRP session key K, salt `Control-Salt`, info `Control-Write-Encryption-Key` (what the sender writes) and `Control-Read-Encryption-Key` (what it reads), 32 bytes each. Each block holds at most 1,024 plain bytes and goes out as a 2-byte little-endian length, then the ciphertext and its 16-byte tag; the length bytes are the AAD. The nonce is 4 zero bytes, then a counter of 8 bytes, little-endian, one counter per direction (`support/chacha20.py`, `Chacha20Cipher8byteNonce`).
5. **First `SETUP`** (`protocols/raop/protocols/airplayv2.py`, `_setup_base`), a binary plist: `deviceID`, `sessionUUID`, `timingPort` (the sender's UDP timing port), `timingProtocol` "NTP", `isMultiSelectAirPlay` true, `groupContainsGroupLeader` false, `macAddress`, `model` "iPhone14,3", `name`, `osBuildVersion` "20F66", `osName` "iPhone OS", `osVersion` "16.5", `senderSupportsRelay` false, `sourceVersion` "690.7.1", `statsCollectionEnabled` false. The reply has `eventPort`.
6. **Event channel** (same function; `protocols/airplay/channels.py`, `EventChannel`): TCP to `eventPort`, encrypted like step 4 but with salt `Events-Salt`, and **reversed**: the sender writes with the `Events-Read-Encryption-Key` key and reads with `Events-Write-Encryption-Key`. The sender answers every request on it with `200 OK` (copying `CSeq` and `Server`, adding `Content-Length: 0` and `Audio-Latency: 0`). pyatv retries the connect up to 5 times, 1 s apart.
7. **Second `SETUP`** (`setup_audio_stream`): `streams` = one dict {`audioFormat` 0x800, `audioMode` "default", `controlPort` (the sender's UDP control port), `ct` 1, `isMedia` true, `latencyMax` 88,200, `latencyMin` 11,025, `shk` (32 bytes), `spf` 352, `sr` 44,100, `type` 96, `supportsDynamicStreamID` false, `streamConnectionID` (the RTSP session id)}. The reply's `streams[0]` has `dataPort` and `controlPort`.
8. **Start** (`stream_client.py`, `send_audio`): the sync loop starts, then the feedback loop (`POST /feedback` every 2 s, errors ignored), then `RECORD`, then `FLUSH` with `Range: npt=0-`, `Session` and `RTP-Info: seq=…;rtptime=…`, then `SET_PARAMETER` with the body `volume: <dB>` (`text/parameters`).
9. **Audio packets** (`stream_client.py`, `_send_packet`; `airplayv2.py`, `send_audio_packet`; `protocols/raop/packets.py`): a 12-byte RTP header (0x80; 0xE0 on the first packet, 0x60 after; sequence; timestamp; SSRC = the RTSP session id), then the 1,408-byte payload encrypted with `shk` (nonce as in step 4, AAD = header bytes 4–11), its 16-byte tag, and the 8 counter bytes of the nonce. The samples are byte-swapped to big-endian (`audio_source.py`, `_to_audio_samples`).
10. **Timing** (`protocols/raop/protocols/__init__.py`, `TimingServer`; `protocols/raop/timing.py`): the speaker sends 32-byte timing requests (type 0x52); the sender answers type 0xD3, sequence 7, with the request's send time as the reference and "now" as both receive and send time. **Sync** (`stream_client.py`, `ControlClient`): 20 bytes every second, 0x90 then 0x80, type 0xD4, sequence 7. **Retransmit** requests (type 0x55) are answered with 0x80 0xD6, the original sequence and the original packet.
11. **Latency** (`protocols/raop/protocols/__init__.py`, `StreamContext`): 22,050 + 44,100 = 66,150 frames. After the clip, the sender keeps sending silence for that many frames, so the speaker plays its buffer out.
12. **End**: `TEARDOWN` with the `Session` header (pyatv sends `StreamContext.rtsp_session`, which stays 0 for AirPlay 2), then the sockets close.

Every RTSP request carries `CSeq` (from 0), `User-Agent: AirPlay/550.10`, `DACP-ID` (16 hex digits), `Active-Remote` (a random 32-bit number) and `Client-Instance` (the same as `DACP-ID`). The URI is `rtsp://<local IP>/<session id>`. `GET /info` and `/feedback` go over RTSP/1.0; pair-setup goes over HTTP/1.1.

### 2.3 Crates (checked with `cargo info` and `cargo tree`, 2026-11-12)

| Crate | Finding | Decision |
|---|---|---|
| `symphonia-bundle-mp3` 0.6.1 | MPL-2.0 | rejected (D82, D83) |
| `plist` 1.10.3 | MIT; pulls in `quick-xml`, `time`, `indexmap`, `base64` | hand-written subset (D82) |
| `mdns-sd` 0.21.7 | MIT/Apache; runs its own daemon thread | hand-written query (D84) |
| `srp` 0.7.0-rc.3 | release candidate, built on `crypto-bigint` | hand-written (D81) |
| `crypto-bigint` 0.7.11 | already in `Cargo.lock` with `alloc`, through `rsa` 0.10 (Deco) | new direct dependency of `lar-hap`, no new code in the binary |
| `ring` 0.17 | has `digest::SHA512`, `hkdf::HKDF_SHA512`, `aead::CHACHA20_POLY1305`, `rand::SystemRandom`; `rustls` already links its ChaCha20-Poly1305 and SHA-512 | everything else in `lar-hap` (D81) |

### 2.4 The siren clip

`~/Downloads/intruder.mp3`: MP3, 2 channels, 24,000 Hz, 160 kbit/s, 45.55 s, 911,040 bytes, most likely the clip HA's siren played. `afconvert -f WAVE -d LEI16@44100 -c 2 intruder.mp3 intruder.wav` (tried in the scratchpad) gives 2 channels at 44,100 Hz, 16-bit, 45.55 s, 8,035,372 bytes of audio. Its chunks are `fmt ` (16 bytes), `FLLR` (4,044 bytes of padding that Apple adds) and `data`, so the WAV reader must skip unknown chunks. `say -o x.wav --data-format=LEI16@44100 "Intruder alert"` renders speech the same way (useful for Phase 10). The WAV file stays out of the repository: it is 8 MB, and its license is unknown.

### 2.5 Phase 1–5 facts that shape this plan

- A plugin is an `Integration` (`crates/lar-plugin-api/src/integration.rs`). Its `call` must return quickly, so playback runs in background tasks, as `lg_thinq` already does with `tokio::spawn`. `Ctx` gives `publish`, `kv_get_json`/`kv_put_json`, `set_health`, `now()` and `cancelled()`. `lar_plugin_api::testing` has `FakeBackend` and `fake_ctx`.
- Entity actions (D1) are routed to whoever owns the target, so `media_player.play_media` reaches the `airplay` plugin.
- `response_variable` works on action steps (`crates/lar-automation/src/exec/call.rs`), so the self-test automation can read the result.
- The monitor alerts only when a plugin stays `Down` for 10 minutes (`plugin_down_after`), not on `Degraded`. Hence D89's automation.
- `lar call <action> [targets] --data JSON` runs an action from the CLI.
- The service runs from `~/Applications/Lar.app`, which has macOS Local Network permission (Dysons and Deco work). TCP to the speakers and UDP to the multicast address should be covered by it. If discovery fails only under the service, `host:` in the config is the fallback (§16).
- Restart the live service only between runs: not within 10 minutes of 00:00, 06:45 or 19:30. A scratch hub for measurements uses port 18124, because the live service has 8124.
- **Phase 5's leftovers also restart the service** (moving `plugins/zwave.yaml` out to pair each remaining sensor). Phase 6's go-live must not overlap with a pairing session.
- **Disk: 14 GB free** on 2026-11-12, of which the shared target directory `~/.cache/lar-target` holds 11 GB. Each agent's own target directory would add several GB (§3.3).

---

## 3. How the work is split

### 3.1 Waves

```
Wave 0   F0  contracts + skeletons: lar-hap, lar-airplay, mock-airplay, airplay-cli, plugins/airplay   (one agent)
         L0  fixtures from the real speakers (orchestrator); Jim's answers
         │
Wave 1   batch A: SR SRP + transient pairing · HK HKDF + ChaCha framing · PX binary plist · RT RTSP + RTP codecs
(8)      batch B: AU WAV + packetizer · DS mDNS discovery · PG the plugin (against FakeSpeakers) · PY the player (against FakeConnector)
         │
Wave 2   CN connection + pairing (needs SR, HK, RT, PX) · ST streaming core (needs RT, AU, HK) · MK mock HomePod (needs SR, HK, RT, PX)
(3)      → A1: the orchestrator runs the silent live pairing test on the four HomePods
         │
Wave 3   SE the session (needs CN, ST; tests with MK)
(1)      │
Wave 4   CL airplay-cli (needs SE, DS, PY)
(1)      │
Wave 5   E   end to end, CI, footprint, docs, live config (needs every card)
         L1  with Jim: first sound, the clip, volume, a busy speaker, the multi-speaker drill (needs CL)
         │
Wave 6   going live with Jim: config, scripts, self-test, service upgrade, siren drill, write-back
```

Critical path: F0 → SR → CN → SE → CL → L1 → wave 6. Everything else runs beside it.

### 3.2 Why this split works

As in Phases 1–5: contracts are frozen first, every file has exactly one owner, every boundary has a fake, and every judgment call is decided in the card.

- **Pure parts are split from the I/O.** TLV8, SRP, the pairing state machines (SR), HKDF and the framing (HK), the plist (PX), RTSP and RTP (RT), the packetizer (AU), the DNS codec (DS) and the streaming core (ST) touch no socket and no clock, so their cards give exact expected bytes.
- **Three seams.** `Connection` runs over any `AsyncRead + AsyncWrite`, so CN tests timeouts over `tokio::io::duplex` with paused time. The player talks to sessions through the `Connector` trait, so PY tests against `FakeConnector` in wave 1. The plugin talks to the library through the `Speakers` trait, so PG tests against `FakeSpeakers` in wave 1.
- **Independent checks, outside our own code:** the HomeKit specification's SRP test vectors (via fast-srp), RFC 8439's ChaCha20-Poly1305 vector, HKDF-SHA-512 values from a separate Python standard-library implementation, binary plists written by Apple's own `plutil`, a real `GET /info` plist and real mDNS answers from Jim's HomePods (L0), WAV files written by Apple's `afconvert` and `say`, and in the end the real speakers (A1 and L1).
- **`mock-airplay` uses `lar-hap` and the `plist`, `rtsp` and `rtp` codecs,** which the outside checks above cover, but none of the connection, streaming, session or player code it tests.
- **The fakes:** `FixedRandom` (SR, HK, CN, ST, SE), a scripted TCP peer inside CN's tests, `MockReceiver` (SE, CL, E), `FakeConnector` (PY), `FakeSpeakers` and `FakeBackend` (PG), a fake mDNS responder on 127.0.0.1 (DS).

### 3.3 Orchestrator checklist

Same as Phase 5 §3.3, with these changes:
- Each chunk is an `Agent` call with `model: sonnet` and `isolation: worktree`. Its prompt is **§4 + §5 + its card**. Agents may read the main plan, this plan's §1–§2 and the Phase 1–5 plans for background.
- Each brief starts with `git merge --ff-only main` and the card's own `CARGO_TARGET_DIR`.
- **Free disk space before wave 1.** With 14 GB free (§2.5), run `cargo clean` on the shared `~/.cache/lar-target` (11 GB, only a build cache) and delete the stray `~/.cache/lar-target-cap …` directory left by Phase 5. Keep 15 GB free: run `df -h ~` before each batch, and delete a card's target directory as soon as it is merged. Agents build without debug info (§4 rule 8), which keeps each target directory small.
- **At most 4 agents at once.**
- Review every diff against its card before merging. Send fixes back to the **same** agent with `SendMessage`.
- After each merge batch, run §4 rule 8 for the whole workspace, plus `cargo deny check`.
- **No agent connects to a real speaker** (D93). After CN merges, the orchestrator runs the silent `pair_live` test once per HomePod (A1) and records the result in §2.1. That needs no sound and no Jim.
- **Nothing restarts the live service before wave 6.** No card touches the other plugins, the automation engine or `lar-history`.

### 3.4 Cargo.lock

F0 adds the five new workspace crates and `crypto-bigint` as a direct dependency (already in the lock). No other chunk adds a crate. If a merge conflicts on `Cargo.lock`, take `main`'s and run `cargo check --workspace`.

---

## 4. Rules for every chunk (paste into every brief)

1. **Read first:** main plan §1, §3, §5 and §7.2; this plan's §1, §2, §5 and your card. Before using a crate, read its docs.rs page for the pinned version (`ring` 0.17, `crypto-bigint` 0.7, `tokio` 1.54, `clap` 4.6, `schemars` 1, `serde-saphyr` 2, `jiff` 0.2 may be newer than you remember). **References**, read for facts only, never copied as code:
   - **pyatv** (MIT) at commit `b277a4c8222e`: `https://github.com/postlund/pyatv/tree/b277a4c8222e/pyatv`, mainly `protocols/raop/`, `protocols/airplay/` and `auth/`. This is the reference for every AirPlay step (§2.2). Where your card and pyatv disagree on a wire detail, follow pyatv and report it.
   - **fast-srp** (MIT) at commit `e3c2c85d8fff`: `src/test/hap_test_data.ts` and `src/test/test_hap_vectors.ts` (SRP test vectors from the HomeKit specification), `src/srp.ts` (which values are padded).
   - Apple's *HomeKit Accessory Protocol Specification, Non-Commercial Version* (TLV8, SRP, HKDF, ChaCha20-Poly1305 framing), RFC 5054 (the 3,072-bit group), RFC 8439 (ChaCha20-Poly1305), RFC 5869 (HKDF), RFC 1035, RFC 6762 and RFC 6763 (DNS, mDNS, DNS-SD), RFC 3550 (RTP), Microsoft's RIFF/WAVE format notes, and the comments in Apple's open-source `CFBinaryPList.c` (APSL, facts only) for the binary plist format.
   - **Never open GPL source** (OwnTone, shairport-sync and similar). If a fact seems to exist only there, report it as an open question.

   Cite the file and function, or the section, for every protocol fact you rely on, in a comment and in your report.
2. **Stay in your files.** Edit only the files your card says you own. If you need a change anywhere else, especially to a §5 contract, don't make it. Finish what you can, and put a "contract change request" with the exact diff in your report.
3. **No new dependencies** beyond `[workspace.dependencies]`.
4. **Lar runs on tokio's single-threaded (`current_thread`) runtime. Never block it:**
   - sockets only through tokio (`TcpStream`, `UdpSocket`)
   - SRP math and file reads only inside `tokio::task::spawn_blocking`
   - no `std::thread::sleep`, no other CPU-heavy work
   - never hold a `std::sync` lock across `.await`

   Every long-running loop also watches for cancellation or a stop command, and exits within 1 s of it (a session's goodbye may take up to 2 s, D88).
5. **Errors:** no `unwrap()`/`expect()` outside tests, unless a comment says why it can't fail. No `unsafe` (the workspace forbids it). `thiserror` types for public errors; `anyhow` only in binaries, the mock and tests. **Never panic on bytes from the network:** every parser returns an error for short, oversized or odd input, and caps every length it reads.
6. **Secrets never leak.** The SRP private values a and b, the session key K, every derived key, the stream key `shk` and nonces never appear in logs, errors, health reasons, `Debug` output or test snapshots. Wrap them in types with a redacting `Debug`, and write a test that proves it. Decrypted RTSP bodies appear only at `trace`.
7. **Tests are deterministic.**
   - **No real speaker, and never a sound** (D93). A test that needs a real speaker is `#[ignore]`, named `*_live`, and reads `AIRPLAY_HOST` (a name, IP or `host:port`).
   - No multicast in tests: discovery tests send to a fake responder on 127.0.0.1.
   - Timing logic over `tokio::io::duplex` or fakes uses `#[tokio::test(start_paused = true)]`. Tests over real localhost sockets use real time, under 3 s of real waiting each; use the short timings that `SessionTiming` allows.
   - Random bytes come from `FixedRandom`. Never depend on the machine's time zone.
8. **Done** means all three pass in your worktree, and then you commit to your branch (replace `<card>` with your card's name in lowercase):
   ```
   CARGO_TARGET_DIR=/Users/jimhe/.cache/lar-target-<card> CARGO_PROFILE_DEV_DEBUG=0 CARGO_BUILD_JOBS=4 PATH=/Users/jimhe/.cargo/bin:/usr/bin:/bin cargo fmt --all --check
   CARGO_TARGET_DIR=/Users/jimhe/.cache/lar-target-<card> CARGO_PROFILE_DEV_DEBUG=0 CARGO_BUILD_JOBS=4 PATH=/Users/jimhe/.cargo/bin:/usr/bin:/bin cargo clippy -p <your crate> --all-targets --all-features -- -D warnings
   CARGO_TARGET_DIR=/Users/jimhe/.cache/lar-target-<card> CARGO_PROFILE_DEV_DEBUG=0 CARGO_BUILD_JOBS=4 PATH=/Users/jimhe/.cargo/bin:/usr/bin:/bin cargo test -p <your crate> --all-features
   ```
   Your shell rejects `source`, heredocs and `$HOME`; write files with the Write tool. Don't build `--release` unless your card says so.
9. **Docs:** a one-line doc comment on every public item. Comments explain *why*, not what.
10. **Report back** in at most 40 lines: what you built and the files you touched; the number of tests and their result, and the exact commands you ran; anything that differs from your card, and why; contract change requests and open questions; the protocol facts you looked up, with their sources.

---

## 5. Contracts (written by F0, frozen once it merges)

Signatures are binding. F0 makes them compile, using `todo!()` where another card owns the body. Pseudocode in `/* … */` shows intent, not exact fields. Every public data type derives `Clone, Debug, PartialEq`, plus `Eq` where it can, except the secret-holding ones, which have a hand-written redacting `Debug`. Neither `lar-hap` nor `lar-airplay` depends on `serde`.

### 5.1 Workspace changes

| Change | Notes |
|---|---|
| New crates | `crates/lar-hap` (`lar-hap`, library), `crates/lar-airplay` (`lar-airplay`, library), `tools/mock-airplay` (`mock-airplay`, library + binary), `tools/airplay-cli` (binary `airplay-cli`), `plugins/airplay` (`lar-plugin-airplay`). Add them to `members` and to `[workspace.dependencies]` as path dependencies. |
| External crates | `crypto-bigint = { version = "0.7", default-features = false, features = ["alloc"] }`. Check with `cargo tree -d` that it stays one version, shared with `rsa`. |
| `lar-hap` dependencies | `ring`, `crypto-bigint`, `thiserror`. |
| `lar-airplay` dependencies | `lar-hap`, `ring`, `tokio` (`rt`, `net`, `time`, `sync`, `io-util`, `macros`), `async-trait`, `thiserror`, `tracing`. Dev: `mock-airplay`, `tokio` (`test-util`), `anyhow`. |
| `mock-airplay` dependencies | `lar-hap`, `lar-airplay` (only its `plist`, `rtsp`, `rtp` and `consts` modules), `tokio`, `clap`, `serde_json`, `anyhow`, `tracing`. |
| `airplay-cli` dependencies | `lar-airplay`, `lar-hap`, `clap`, `tokio` (`signal`), `anyhow`, `tracing`, `tracing-subscriber`. Dev: `mock-airplay`. |
| `lar-plugin-airplay` dependencies | `lar-plugin-api`, `lar-airplay`, `async-trait`, `anyhow`, `jiff`, `schemars`, `serde`, `serde_json`, `thiserror`, `tokio`, `tracing`. Dev: `lar-plugin-api` (`testing`), `tokio` (`test-util`). |
| `lar` | Feature `airplay = ["dep:lar-plugin-airplay"]`, added to `default`; `lar-plugin-airplay` optional; `mock-airplay` as a dev-dependency (E). `plugins.rs` gains the `airplay` entries. |
| The dev-dependency cycle | `lar-airplay`'s integration tests use `mock-airplay`, which depends on `lar-airplay`. Cargo allows this for integration tests (`tests/*.rs`). F0 proves it with one trivial test; if cargo refuses, F0 moves SE's future tests to `tools/mock-airplay/tests/session.rs`, updates §5.2 in its report, and stops for the orchestrator. |
| `deny.toml` | No change expected. If `cargo deny check` fails, F0 reports it and stops; it doesn't add exceptions. |

### 5.2 File ownership

```
Cargo.toml                                                                              [F0]
crates/lar-hap/   Cargo.toml  src/lib.rs (in full)  src/tlv8.rs (in full)  tests/tlv8.rs  [F0]
                  src/kdf.rs  src/cipher.rs (signatures)                                [F0]
                  (bodies)  tests/kdf.rs  tests/cipher.rs  tests/fixtures/hkdf/*        [HK]
                  src/srp.rs (signatures, N_3072 in full)  src/pairing.rs (signatures)  [F0]
                  (bodies)  tests/srp.rs  tests/pairing.rs  tests/fixtures/srp/*        [SR]
crates/lar-airplay/ Cargo.toml  src/lib.rs (in full)  src/consts.rs (in full)  tests/cycle.rs  [F0]
                  tests/fixtures/info_homepod_mini.bplist  tests/fixtures/mdns/*         [L0, committed by the orchestrator]
                  src/plist.rs (signatures) → (bodies)  tests/plist.rs  tests/fixtures/plist/*        [F0 → PX]
                  src/rtsp.rs  src/rtp.rs (signatures) → (bodies)  tests/rtsp.rs  tests/rtp.rs        [F0 → RT]
                  src/audio.rs (signatures) → (bodies)  tests/audio.rs  tests/fixtures/wav/*          [F0 → AU]
                  src/discovery.rs (signatures) → (bodies)  tests/discovery.rs                         [F0 → DS]
                  src/conn.rs (signatures) → (bodies)  tests/conn.rs                                   [F0 → CN]
                  src/stream.rs (signatures) → (bodies)  tests/stream.rs                               [F0 → ST]
                  src/session.rs (signatures) → (bodies)  tests/session.rs                             [F0 → SE]
                  src/player.rs  src/testing.rs (signatures) → (bodies)  tests/player.rs               [F0 → PY]
                  tests/fixtures/real_session.txt                                        [L1, committed by the orchestrator]
tools/mock-airplay/  Cargo.toml  src/main.rs (in full)  src/lib.rs (signatures)         [F0]
                     src/lib.rs (bodies)  src/receiver.rs  src/udp.rs  tests/mock.rs    [MK]
tools/airplay-cli/   Cargo.toml  src/main.rs (clap definitions, dispatch to todo!())    [F0]
                     src/discover.rs  src/info.rs  src/play.rs  src/target.rs  src/capture.rs  tests/cli.rs  [CL]
plugins/airplay/     Cargo.toml  src/config.rs (in full)  src/fake.rs (in full)  tests/schema.rs  [F0]
                     src/lib.rs (Speakers seam, entity ids, skeleton)                   [F0]
                     src/lib.rs (bodies)  src/actions.rs  src/real.rs  src/plugin_tests.rs  [PG]
crates/lar/          Cargo.toml  src/plugins.rs                                         [F0]
                     tests/airplay_e2e.rs                                               [E]
dev/live-config/plugins/airplay.yaml  dev/live-config/scripts/homepod_siren.yaml        [E]
dev/live-config/scripts/homepod_siren_stop.yaml  dev/live-config/automations/airplay_self_test.yaml  [E]
dev/live-config/media/README.md  dev/ci-config/**  .github/workflows/ci.yml             [E]
budgets.toml  bench/BASELINE.md  docs/airplay.md                                        [E]
phase-6-plan.md §2, §17                                                                 [the orchestrator]
```

### 5.3 `lar-hap`

`lib.rs` and `tlv8.rs` are written by F0 in full.

```rust
// lib.rs
pub mod tlv8;     // F0
pub mod kdf;      // HK
pub mod cipher;   // HK
pub mod srp;      // SR
pub mod pairing;  // SR

/// Random bytes: `SystemRandom` in production, `FixedRandom` in tests.
pub trait Random: Send + Sync { fn fill(&self, buf: &mut [u8]); }
/// `ring::rand::SystemRandom`. Its fill fails only when the OS has no random source.
pub struct SystemRandom;
/// Byte n of the whole stream, across calls, is (seed + n) as u8. Tests only.
#[doc(hidden)] pub struct FixedRandom { /* seed: u8, AtomicU64 position */ }
impl FixedRandom { pub fn new(seed: u8) -> Self }

/// The SRP session key K (64 bytes). Debug prints "SessionKey(..)".
#[derive(Clone, PartialEq, Eq)] pub struct SessionKey(/* Vec<u8> */);
impl SessionKey { pub fn from_bytes(b: Vec<u8>) -> Self; pub fn as_bytes(&self) -> &[u8] }
/// A 32-byte symmetric key. Debug prints "Key32(..)".
#[derive(Clone, PartialEq, Eq)] pub struct Key32(/* [u8; 32] */);
impl Key32 { pub fn from_bytes(b: [u8; 32]) -> Self; pub fn as_bytes(&self) -> &[u8; 32] }

// tlv8.rs (HAP spec, TLV8; pyatv auth/hap_tlv8.py)
pub mod tag { pub const METHOD: u8 = 0x00; pub const IDENTIFIER: u8 = 0x01; pub const SALT: u8 = 0x02;
  pub const PUBLIC_KEY: u8 = 0x03; pub const PROOF: u8 = 0x04; pub const ENCRYPTED_DATA: u8 = 0x05;
  pub const STATE: u8 = 0x06; pub const ERROR: u8 = 0x07; pub const RETRY_DELAY: u8 = 0x08;
  pub const SIGNATURE: u8 = 0x0A; pub const FLAGS: u8 = 0x13; }
pub const FLAG_TRANSIENT: u8 = 0x10;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ErrorCode { Unknown, Authentication, Backoff, MaxPeers, MaxTries, Unavailable, Busy, Other(u8) }
impl ErrorCode { pub fn from_byte(b: u8) -> Self; pub fn name(self) -> &'static str }
/// Ordered items; Debug shows tags and lengths only, never values.
#[derive(Clone, Default, PartialEq, Eq)] pub struct Tlv8 { /* Vec<(u8, Vec<u8>)> */ }
impl Tlv8 {
    pub fn new() -> Self;
    pub fn with(self, tag: u8, value: impl Into<Vec<u8>>) -> Self;
    pub fn get(&self, tag: u8) -> Option<&[u8]>;
    pub fn state(&self) -> Option<u8>;
    pub fn error(&self) -> Option<ErrorCode>;
    /// Values over 255 bytes become consecutive items of the same tag (255, 255, …, rest).
    pub fn encode(&self) -> Vec<u8>;
    /// Joins consecutive items of the same tag back into one value.
    pub fn decode(bytes: &[u8]) -> Result<Tlv8, TlvError>;
}
#[derive(Clone, Debug, thiserror::Error, PartialEq)]
pub enum TlvError { #[error("TLV item {tag:#04x} is cut short")] Short { tag: u8 } }

// kdf.rs (HK)
/// HKDF-SHA-512 with a 32-byte output (pyatv auth/hap_srp.py, hkdf_expand).
pub fn hkdf_sha512_32(ikm: &[u8], salt: &[u8], info: &[u8]) -> Key32;
/// The two keys of one connection, from this side's point of view. Debug redacted.
#[derive(Clone, PartialEq, Eq)] pub struct KeyPair { pub write: Key32, pub read: Key32 }
pub fn derive_pair(shared: &SessionKey, salt: &str, write_info: &str, read_info: &str) -> KeyPair;

// cipher.rs (HK)
pub const TAG_LEN: usize = 16;
pub const FRAME_MAX: usize = 1024;
#[derive(Clone, Debug, thiserror::Error, PartialEq)]
pub enum CipherError { #[error("authentication failed")] Auth, #[error("frame of {0} bytes is over 1,024")] FrameTooLong(usize) }
/// 4 zero bytes, then the counter as 8 bytes little-endian (pyatv support/chacha20.py).
pub fn nonce(counter: u64) -> [u8; 12];
/// ChaCha20-Poly1305 with an explicit nonce; the result is ciphertext followed by the tag.
pub fn seal(key: &Key32, nonce: [u8; 12], aad: &[u8], plain: &[u8]) -> Vec<u8>;
pub fn open(key: &Key32, nonce: [u8; 12], aad: &[u8], sealed: &[u8]) -> Result<Vec<u8>, CipherError>;
/// One direction: the counter starts at 0 and goes up by 1 per sealed or successfully opened message.
pub struct CounterCipher { /* Key32, u64 */ }   // Debug redacted
impl CounterCipher {
    pub fn new(key: Key32) -> Self;
    pub fn counter(&self) -> u64;
    pub fn seal(&mut self, aad: &[u8], plain: &[u8]) -> Vec<u8>;
    pub fn open(&mut self, aad: &[u8], sealed: &[u8]) -> Result<Vec<u8>, CipherError>;
}
/// HAP's framing for a byte stream (pyatv auth/hap_session.py): blocks of at most 1,024 plain bytes,
/// each sent as its 2-byte little-endian length, then the sealed block; the length bytes are the AAD.
pub struct FramedSession { /* out: CounterCipher (keys.write), inp: CounterCipher (keys.read), buffer */ }
impl FramedSession {
    pub fn new(keys: KeyPair) -> Self;
    pub fn seal(&mut self, plain: &[u8]) -> Vec<u8>;
    pub fn push(&mut self, wire: &[u8]);
    /// The plaintext of every complete block received so far (possibly empty).
    pub fn open_available(&mut self) -> Result<Vec<u8>, CipherError>;
}

// srp.rs (SR). SRP-6a, 3,072-bit group of RFC 5054 appendix A, g = 5, SHA-512 (HAP spec; fast-srp src/srp.ts).
pub const N_3072: [u8; 384] = [/* F0 copies it from RFC 5054; SR checks it */];
pub const G: u8 = 5;
#[derive(Clone, Debug, thiserror::Error, PartialEq)]
pub enum SrpError { #[error("the other side's public key is invalid")] BadPublic,
                    #[error("the proof does not match")] BadProof,
                    #[error("{0} has the wrong length")] Length(&'static str) }
pub struct SrpClient { /* a, A */ }   // Debug redacted
impl SrpClient {
    /// a = 32 random bytes, A = g^a mod N. One 3,072-bit modpow: call it off the async runtime.
    pub fn new(rng: &dyn Random) -> Self;
    #[doc(hidden)] pub fn with_private(a: &[u8]) -> Self;
    /// A, 384 bytes big-endian.
    pub fn public(&self) -> Vec<u8>;
    /// u, x, S, K and M1 from the server's salt and B (two modpows).
    pub fn process(&self, user: &[u8], password: &[u8], salt: &[u8], server_public: &[u8]) -> Result<SrpClientProof, SrpError>;
}
pub struct SrpClientProof { /* K, M1, expected M2 */ }   // Debug redacted
impl SrpClientProof {
    pub fn m1(&self) -> [u8; 64];
    /// Checks M2 = H(A | M1 | K) in constant time and hands out K.
    pub fn verify_server(self, m2: &[u8]) -> Result<SessionKey, SrpError>;
}
pub struct SrpServer { /* b, B, v, salt, user */ }   // Debug redacted
impl SrpServer {
    /// A 16-byte salt and a 32-byte b from `rng`.
    pub fn new(rng: &dyn Random, user: &[u8], password: &[u8]) -> Self;
    #[doc(hidden)] pub fn with_private(user: &[u8], password: &[u8], salt: &[u8], b: &[u8]) -> Self;
    pub fn salt(&self) -> &[u8];
    /// B, 384 bytes big-endian.
    pub fn public(&self) -> Vec<u8>;
    /// Checks the client's M1; returns K and M2.
    pub fn verify_client(&self, client_public: &[u8], m1: &[u8]) -> Result<(SessionKey, [u8; 64]), SrpError>;
}

// pairing.rs (SR). Transient pair-setup, M1–M4 (pyatv protocols/airplay/auth/hap_transient.py). Sans-IO.
pub const TRANSIENT_PIN: &str = "3939";
pub const USERNAME: &str = "Pair-Setup";
#[derive(Clone, Debug, thiserror::Error, PartialEq)]
pub enum PairingError { #[error("the device refused pairing: {}", .0.name())] Refused(ErrorCode),
                        #[error("bad pairing message: {0}")] Malformed(String),
                        #[error("the device's proof does not match")] BadProof,
                        #[error("pairing step out of order")] OutOfOrder }
/// Client side. The caller POSTs each message to /pair-setup. Send, so it can move into spawn_blocking.
pub struct TransientClient { /* state */ }
impl TransientClient {
    pub fn new() -> Self;
    /// M1: Method 0, State 1, Flags 0x10, in pyatv's order.
    pub fn m1(&mut self) -> Vec<u8>;
    /// Reads M2 (salt, B; or an Error item) and returns M3 (State 3, A, M1 proof). Heavy.
    pub fn m3(&mut self, m2: &[u8], rng: &dyn Random) -> Result<Vec<u8>, PairingError>;
    /// Reads M4 (the proof M2, or an Error item) and returns K.
    pub fn finish(&mut self, m4: &[u8]) -> Result<SessionKey, PairingError>;
}
/// Device side: for mock-airplay now, and the HomeKit accessory in Phase 7.
pub struct TransientServer { /* state */ }
impl TransientServer {
    pub fn new(pin: &str) -> Self;
    /// Reads M1 and returns M2. Heavy.
    pub fn m2(&mut self, m1: &[u8], rng: &dyn Random) -> Result<Vec<u8>, PairingError>;
    /// Reads M3 and returns M4, plus K when the client's proof matched (otherwise M4 carries Error 0x02).
    pub fn m4(&mut self, m3: &[u8]) -> (Vec<u8>, Option<SessionKey>);
}
```

### 5.4 `lar-airplay`: `lib.rs` and `consts.rs` (F0 writes both in full)

```rust
// lib.rs
pub mod consts; pub mod plist; pub mod rtsp; pub mod rtp; pub mod audio; pub mod discovery;
pub mod conn; pub mod stream; pub mod session; pub mod player;
#[doc(hidden)] pub mod testing;    // FakeConnector (PY)
pub use lar_hap::{Random, SystemRandom};

#[derive(Clone, Debug, thiserror::Error, PartialEq)]
pub enum AirPlayError {
    #[error("can't reach {0}")] Unreachable(String),
    #[error("the speaker refused pairing ({0}); in the Home app, check that \"Allow Speaker & TV Access\" lets everyone on this network play")] PairingRefused(String),
    #[error("pairing failed: {0}")] Pairing(String),
    #[error("the speaker is busy")] Busy,
    #[error("the speaker answered {status} to {method}")] Status { method: String, status: u16 },
    #[error("timed out waiting for {0}")] Timeout(String),
    #[error("the connection closed")] Closed,
    #[error("protocol error: {0}")] Protocol(String),
    #[error("this speaker can't be used: {0}")] Unsupported(String),
    #[error("clip: {0}")] Clip(String),
    #[error("{0}")] Io(String),
    #[error("shutting down")] ShuttingDown,
}
/// One speaker to play to, already resolved.
#[derive(Clone, Debug, PartialEq, Eq)] pub struct Target { pub name: String, pub addr: SocketAddr }
#[derive(Clone, Copy, Debug, PartialEq, Eq)] pub enum Repeat { Once, Times(u32), Forever }
#[derive(Clone, Debug, PartialEq)]
pub struct PlayOptions {
    /// 0.0–1.0 (D87); None keeps the speaker's current volume.
    pub volume: Option<f32>,
    pub repeat: Repeat,
    /// Enforced by `Player` across reconnects; `Session::play` ignores it.
    pub max_duration: Option<Duration>,
}
/// Sent to a playing session.
#[derive(Clone, Debug, PartialEq)] pub enum Command { SetVolume(f32), Stop }
#[derive(Clone, Copy, Debug, PartialEq, Eq)] pub enum PlayEnd { Finished, Stopped, TimedOut }
/// Who Lar says it is in SETUP (D90).
#[derive(Clone, Debug, PartialEq, Eq)] pub struct SenderIdentity { pub device_id: String, pub name: String }
impl SenderIdentity { pub fn random(rng: &dyn Random) -> Self }   // "02:xx:xx:xx:xx:xx", name "Lar"
/// 0.0–1.0 → dB (pyatv protocols/airplay/utils.py, pct_to_dbfs): linear onto −30…0, and 0.0 → −144.
pub fn volume_to_db(volume: f32) -> f32;

// consts.rs: every value cites its source in a comment
pub const USER_AGENT: &str = "AirPlay/550.10";                      // support/rtsp.py
pub const PAIR_USER_AGENT: &str = "AirPlay/320.20";                 // protocols/airplay/auth/hap_transient.py
pub const HKP_TRANSIENT: &str = "4";                                // X-Apple-HKP, ibid.
pub const CONTROL_SALT: &str = "Control-Salt";                      // protocols/airplay/auth/__init__.py
pub const CONTROL_WRITE: &str = "Control-Write-Encryption-Key";
pub const CONTROL_READ: &str = "Control-Read-Encryption-Key";
pub const EVENTS_SALT: &str = "Events-Salt";                        // protocols/raop/protocols/airplayv2.py
pub const EVENTS_WRITE: &str = "Events-Write-Encryption-Key";
pub const EVENTS_READ: &str = "Events-Read-Encryption-Key";
pub const BPLIST_TYPE: &str = "application/x-apple-binary-plist";
pub const STREAM_TYPE_REALTIME: i64 = 96;                           // airplayv2.py, setup_audio_stream
pub const COMPRESSION_PCM: i64 = 1;
pub const AUDIO_FORMAT_PCM_44100_16_2: i64 = 0x800;
pub const SAMPLE_RATE: u32 = 44_100;
pub const FRAMES_PER_PACKET: u32 = 352;                             // support/rtsp.py
pub const BYTES_PER_PACKET: usize = 1_408;                          // 352 frames × 2 channels × 2 bytes
pub const PCM_BIG_ENDIAN: bool = true;                              // audio_source.py, _to_audio_samples; L1 confirms by ear
pub const LATENCY_FRAMES: u32 = 66_150;                             // protocols/raop/protocols/__init__.py, StreamContext
pub const LATENCY_MIN: i64 = 11_025;                                // airplayv2.py
pub const LATENCY_MAX: i64 = 88_200;
pub const MAX_BURST: usize = 32;                                    // D91
pub const DEFAULT_PORT: u16 = 7000;
pub const MDNS_SERVICE: &str = "_airplay._tcp.local";
pub const MAX_CLIP_SECS: u32 = 120;                                 // D83
pub const DB_MIN: f32 = -30.0; pub const DB_MAX: f32 = 0.0; pub const DB_MUTE: f32 = -144.0;  // airplay/utils.py
pub const START_TIMEOUT: Duration = Duration::from_secs(10);        // D85
pub const STOP_TIMEOUT: Duration = Duration::from_secs(2);          // D88
pub const BUSY_TRIES: u32 = 3;                                      // D86
pub const RECONNECT_MAX: Duration = Duration::from_secs(30);        // D86
```

### 5.5 The codecs: `plist.rs` (PX), `rtsp.rs` and `rtp.rs` (RT)

```rust
// plist.rs: "bplist00", the subset AirPlay uses
#[derive(Clone, Debug, PartialEq)]
pub enum Value { Bool(bool), Int(i64), Real(f64), String(String), Data(Vec<u8>), Date(f64),
                 Array(Vec<Value>), Dict(Vec<(String, Value)>) /* keeps order */ }
impl Value {
    pub fn get(&self, key: &str) -> Option<&Value>;
    pub fn as_int(&self) -> Option<i64>;
    pub fn as_real(&self) -> Option<f64>;   // an Int counts too
    pub fn as_str(&self) -> Option<&str>;
    pub fn as_data(&self) -> Option<&[u8]>;
    pub fn as_bool(&self) -> Option<bool>;
    pub fn as_array(&self) -> Option<&[Value]>;
    pub fn dict(pairs: Vec<(&str, Value)>) -> Value;
}
pub fn to_bplist(value: &Value) -> Vec<u8>;
pub fn from_bplist(bytes: &[u8]) -> Result<Value, PlistError>;   // depth ≤ 32, objects ≤ 65,536, no cycles
#[derive(Clone, Debug, thiserror::Error, PartialEq)]
pub enum PlistError { NotBplist, Truncated, BadOffset, Cycle, TooDeep, TooMany, Unsupported(u8), BadText }

// rtsp.rs: requests and responses for RTSP/1.0 and HTTP/1.1
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Request { pub method: String, pub uri: String, pub protocol: String,
                     pub headers: Vec<(String, String)>, pub body: Vec<u8> }
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Response { pub protocol: String, pub status: u16, pub reason: String,
                      pub headers: Vec<(String, String)>, pub body: Vec<u8> }
impl Request {
    pub fn new(method: &str, uri: &str, protocol: &str) -> Self;
    pub fn with_header(self, name: &str, value: impl ToString) -> Self;
    pub fn with_body(self, content_type: &str, body: Vec<u8>) -> Self;
    pub fn header(&self, name: &str) -> Option<&str>;   // case-insensitive
    pub fn encode(&self) -> Vec<u8>;                    // adds Content-Length when the body isn't empty
}
impl Response {
    pub fn new(protocol: &str, status: u16, reason: &str) -> Self;
    pub fn with_header(self, name: &str, value: impl ToString) -> Self;
    pub fn with_body(self, content_type: &str, body: Vec<u8>) -> Self;
    pub fn header(&self, name: &str) -> Option<&str>;
    pub fn encode(&self) -> Vec<u8>;
}
pub const MAX_HEAD: usize = 16 * 1024;
pub const MAX_BODY: usize = 1024 * 1024;
/// Ok(None) until a whole message is in `buf`; Ok(Some((message, bytes used))) once it is.
pub fn parse_request(buf: &[u8]) -> Result<Option<(Request, usize)>, RtspError>;
pub fn parse_response(buf: &[u8]) -> Result<Option<(Response, usize)>, RtspError>;
#[derive(Clone, Debug, thiserror::Error, PartialEq)]
pub enum RtspError { #[error("malformed message: {0}")] Malformed(String), #[error("message too large")] TooLarge }

// rtp.rs (pyatv protocols/raop/packets.py and timing.py)
/// NTP time, 32.32 fixed point since 1900.
#[derive(Clone, Copy, Debug, PartialEq, Eq)] pub struct NtpTime(pub u64);
impl NtpTime {
    pub fn from_unix(since_epoch: Duration) -> Self;   // + 0x83AA7E80 seconds
    pub fn secs(self) -> u32; pub fn frac(self) -> u32;
    pub fn add_frames(self, frames: u64, rate: u32) -> Self;
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AudioHeader { pub first: bool, pub seq: u16, pub timestamp: u32, pub ssrc: u32 }
impl AudioHeader { pub fn encode(&self) -> [u8; 12]; pub fn decode(b: &[u8]) -> Result<Self, RtpError> }
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SyncPacket { pub first: bool, pub rtp_minus_latency: u32, pub ntp: NtpTime, pub rtp_now: u32 }
impl SyncPacket { pub fn encode(&self) -> [u8; 20]; pub fn decode(b: &[u8]) -> Result<Self, RtpError> }
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TimingPacket { pub reply: bool, pub seq: u16, pub reference: NtpTime, pub received: NtpTime, pub sent: NtpTime }
impl TimingPacket { pub fn encode(&self) -> [u8; 32]; pub fn decode(b: &[u8]) -> Result<Self, RtpError> }
/// pyatv TimingServer.datagram_received: reply, seq 7, reference = the request's send time, received = sent = now.
pub fn timing_reply(request: &TimingPacket, now: NtpTime) -> TimingPacket;
#[derive(Clone, Copy, Debug, PartialEq, Eq)] pub struct RetransmitRequest { pub first_seq: u16, pub count: u16 }
impl RetransmitRequest { pub fn encode(&self) -> [u8; 8]; pub fn decode(b: &[u8]) -> Result<Self, RtpError> }
/// 0x80 0xD6, the original sequence number, then the original packet.
pub fn retransmit_reply(original: &[u8]) -> Vec<u8>;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind { Timing, TimingReply, Sync, RetransmitRequest, RetransmitReply, Audio, Unknown(u8) }
pub fn kind(packet: &[u8]) -> Kind;   // from byte 1 without the marker bit
#[derive(Clone, Debug, thiserror::Error, PartialEq)] pub enum RtpError { #[error("packet too short")] Short, #[error("unexpected packet type {0:#04x}")] Type(u8) }
```

### 5.6 Audio (AU)

```rust
/// Interleaved 16-bit samples. Clones share the samples. Debug shows frames and channels only.
#[derive(Clone, PartialEq)] pub struct Clip { /* channels: u16, samples: Arc<[i16]> */ }
impl Clip {
    pub fn from_wav(bytes: &[u8]) -> Result<Clip, ClipError>;
    /// Blocking file read: call it inside spawn_blocking.
    pub fn load(path: &Path) -> Result<Clip, ClipError>;
    /// Stereo sine at −12 dBFS with 5 ms fades at both ends.
    pub fn tone(hz: u32, ms: u32) -> Clip;
    pub fn silence(ms: u32) -> Clip;
    pub fn frames(&self) -> u64;
    pub fn channels(&self) -> u16;
    pub fn duration(&self) -> Duration;
}
#[derive(Clone, Debug, thiserror::Error, PartialEq)]
pub enum ClipError {
    #[error("can't read {0}")] Io(String),
    #[error("not a WAV file")] NotWav,
    /// Names what is wrong and gives the afconvert and ffmpeg commands that fix it.
    #[error("{0}")] Unsupported(String),
    #[error("the clip is {0} s long; the limit is 120 s")] TooLong(u32),
    #[error("the clip has no audio")] Empty,
}
/// Turns a clip and a repeat into 352-frame packets of stereo PCM in the wire's byte order.
/// Packet n is a pure function of n, so a retransmit can rebuild it (D91).
pub struct Packetizer { /* clip, repeat */ }
impl Packetizer {
    pub fn new(clip: Clip, repeat: Repeat) -> Self;
    /// Packet n's 1,408 bytes, or None past the end. Repeats run on without a gap; the very last packet is zero-padded.
    pub fn payload(&self, n: u64) -> Option<[u8; 1408]>;
    /// The number of packets; None for Forever.
    pub fn packets(&self) -> Option<u64>;
}
```

### 5.7 Discovery (DS)

```rust
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SpeakerInfo {
    pub name: String,                 // the instance name, for example "Living Room"
    pub host: String,                 // the SRV target, for example "Living-Room.local"
    pub addrs: Vec<IpAddr>,
    pub port: u16,
    pub device_id: String,
    pub model: String,
    pub os_version: Option<String>,      // osvers
    pub source_version: Option<String>,  // srcvers
    pub features: u64,
    pub flags: u32,
    pub acl: Option<u32>,
}
impl SpeakerInfo {
    pub fn airplay2(&self) -> bool;           // feature bit 38 or 48
    pub fn transient_pairing(&self) -> bool;  // bit 43 or 48
    pub fn pin_required(&self) -> bool;       // flags 0x8 or 0x200
    pub fn password_required(&self) -> bool;  // flags 0x80, or pw=true
    pub fn home_only(&self) -> bool;          // acl == 1
    /// Ok, or the first reason in D80's order, in words a user understands.
    pub fn usable(&self) -> Result<(), String>;
    pub fn is_homepod(&self) -> bool;         // model starts with "AudioAccessory"
    pub fn session_active(&self) -> bool;     // flags bit 17; unconfirmed until L1
}
/// "0xLOW,0xHIGH" or "0xVALUE" (pyatv utils.parse_features).
pub fn parse_features(text: &str) -> Option<u64>;
/// One PTR question, id 0, no flags.
pub fn query(service: &str) -> Vec<u8>;
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Record { Ptr { name: String, target: String }, Srv { name: String, port: u16, target: String },
                  Txt { name: String, entries: Vec<(String, String)> }, A { name: String, addr: Ipv4Addr },
                  Aaaa { name: String, addr: Ipv6Addr }, Other { name: String, rtype: u16 } }
/// Every record in every section; name compression handled; loops and overruns are errors.
pub fn parse_message(bytes: &[u8]) -> Result<Vec<Record>, DnsError>;
/// Joins PTR → SRV, TXT → A by name, without regard to case.
pub fn speakers(records: &[Record]) -> Vec<SpeakerInfo>;
/// D84: three sends to 224.0.0.251:5353 from an ordinary port, answers collected for `timeout`.
pub async fn discover(timeout: Duration) -> Result<Vec<SpeakerInfo>, AirPlayError>;
/// The same, sent to `dest` (a fake responder on 127.0.0.1 in tests).
pub async fn discover_via(dest: SocketAddr, timeout: Duration) -> Result<Vec<SpeakerInfo>, AirPlayError>;
#[derive(Clone, Debug, thiserror::Error, PartialEq)] pub enum DnsError { #[error("DNS message: {0}")] Malformed(&'static str) }
```

### 5.8 The connection (CN)

```rust
/// Ids that tie one sender's requests together (§2.2, last paragraph).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SenderIds { pub dacp_id: String, pub active_remote: u32, pub session_id: u32 }
impl SenderIds { pub fn random(rng: &dyn Random) -> Self }
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConnTiming { pub connect: Duration /* 3 s */, pub response: Duration /* 4 s, rtsp.py exchange */ }
impl Default for ConnTiming { /* the values above */ }
/// One RTSP/HTTP connection to a speaker. Generic so tests can use tokio::io::duplex.
pub struct Connection<S = TcpStream> { /* stream, Option<FramedSession>, cseq, ids, addrs, K */ }
impl Connection<TcpStream> {
    pub async fn connect(addr: SocketAddr, ids: SenderIds, timing: ConnTiming) -> Result<Self, AirPlayError>;
}
impl<S: AsyncRead + AsyncWrite + Unpin + Send> Connection<S> {
    pub fn from_stream(stream: S, local: SocketAddr, peer: SocketAddr, ids: SenderIds, timing: ConnTiming) -> Self;
    /// Transient pair-setup (§2.2 step 3), then every byte both ways is encrypted with the Control keys.
    /// The SRP math runs on spawn_blocking. Retried once with fresh randomness after BadProof or
    /// Refused(Authentication) (D81).
    pub async fn pair_transient(&mut self, rng: Arc<dyn Random>) -> Result<(), AirPlayError>;
    /// Adds CSeq, User-Agent, DACP-ID, Active-Remote and Client-Instance, then waits for the response with the
    /// same CSeq. A request from the speaker in between is answered 200 OK. 453 → Busy; another non-2xx → Status.
    pub async fn request(&mut self, req: Request) -> Result<Response, AirPlayError>;
    /// GET /info, plain or encrypted, whichever the connection is at.
    pub async fn info(&mut self) -> Result<plist::Value, AirPlayError>;
    /// rtsp://<local IP>/<session id>
    pub fn uri(&self) -> String;
    pub fn local_addr(&self) -> SocketAddr;
    pub fn peer_addr(&self) -> SocketAddr;
    pub fn ids(&self) -> &SenderIds;
    /// The event channel's keys, reversed as pyatv does (§2.2 step 6). None before pairing.
    pub fn event_keys(&self) -> Option<KeyPair>;
    pub async fn close(self);
}
```

### 5.9 The streaming core (ST), with no I/O

```rust
#[derive(Clone)]   // Debug redacted (the key)
pub struct StreamParams { pub ssrc: u32, pub first_seq: u16, pub audio_key: Key32, pub start_ntp: NtpTime }
pub struct Streamer { /* packetizer, CounterCipher, next packet index, sync state */ }
impl Streamer {
    pub fn new(params: StreamParams, packetizer: Packetizer) -> Self;
    /// Every audio packet due by `elapsed` since the start, at most MAX_BURST. Packet n is due at
    /// n × 352 / 44,100 s. After the clip, LATENCY_FRAMES of silence follow (§2.2 step 11).
    /// A packet is header ‖ seal(audio_key, nonce(counter), aad = header[4..12], payload) ‖ counter as 8 bytes LE.
    pub fn due(&mut self, elapsed: Duration) -> Vec<Vec<u8>>;
    /// When the next packet is due; None once finished.
    pub fn next_due(&self) -> Option<Duration>;
    pub fn finished(&self) -> bool;
    /// The sync packet for the current position: the first has 0x90, later ones 0x80.
    pub fn sync(&mut self) -> [u8; 20];
    /// Replies to a datagram on the control port. Retransmits are rebuilt from the clip with a new counter;
    /// sequence numbers more than 1,024 packets old, and anything unknown, get no reply.
    pub fn on_control(&mut self, datagram: &[u8]) -> Vec<Vec<u8>>;
    /// Sequence number and RTP time of the next packet (for FLUSH's RTP-Info).
    pub fn next_seq(&self) -> u16;
    pub fn rtp_time(&self) -> u32;
    pub fn packets_sent(&self) -> u64;
}
/// The answer to a datagram on the timing port, if it is a timing request.
pub fn timing_reply(datagram: &[u8], now: NtpTime) -> Option<[u8; 32]>;
```

RTP timestamps: packet n has `LATENCY_FRAMES + n × 352` (wrapping). A sync packet has `rtp_now` = the next packet's timestamp, `rtp_minus_latency` = `rtp_now − LATENCY_FRAMES`, and `ntp` = `start_ntp` plus the frames sent so far.

### 5.10 The session and the self-test (SE)

```rust
/// Timings tests can shorten. Default: the values in consts.rs and §2.2.
#[derive(Clone, Debug, PartialEq)]
pub struct SessionTiming { pub conn: ConnTiming, pub feedback_every: Duration /* 2 s */,
                           pub sync_every: Duration /* 1 s */, pub feedback_misses: u32 /* 3 */,
                           pub event_connect_tries: u32 /* 5 */, pub event_retry: Duration /* 1 s */ }
#[derive(Clone)]   // Debug omits rng
pub struct SessionConfig { pub identity: SenderIdentity, pub rng: Arc<dyn Random>, pub timing: SessionTiming }
pub struct Session { /* Connection, three UDP sockets, ports, event channel task, initial volume, stream key */ }
impl Session {
    /// Connect, plain GET /info, pair, first SETUP, event channel, second SETUP (§2.2 steps 2–7).
    pub async fn open(target: &Target, cfg: &SessionConfig) -> Result<Session, AirPlayError>;
    /// §2.2 steps 8–12. Sends on `started` after the first audio packet is out. Plays until the clip ends,
    /// a Stop arrives or an error. Always restores the initial volume (D87) and sends FLUSH and TEARDOWN,
    /// within STOP_TIMEOUT. Three missed feedbacks in a row, or the TCP connection closing, end it with an error.
    pub async fn play(self, clip: Clip, opts: PlayOptions, commands: mpsc::Receiver<Command>,
                      started: oneshot::Sender<()>) -> Result<PlayEnd, AirPlayError>;
    /// The speaker's GET /info.
    pub fn info(&self) -> &plist::Value;
}
#[derive(Clone, Debug, PartialEq)]
pub struct SelfTestReport { pub name: String, pub model: Option<String>, pub source_version: Option<String>,
                            pub connect_ms: u32, pub pair_ms: u32, pub stream_ms: Option<u32> }
/// Light: connect, GET /info, pair, encrypted GET /info, close. Deep: a whole session that plays 1 s of
/// silence at volume 0.0 (D89).
pub async fn self_test(target: &Target, cfg: &SessionConfig, deep: bool) -> Result<SelfTestReport, AirPlayError>;
```

### 5.11 The player (PY)

```rust
#[async_trait]
pub trait Connector: Send + Sync + 'static {
    /// Opens a session to `target` and plays until it ends. Sends on `started` once audio flows.
    async fn play(&self, target: Target, clip: Clip, opts: PlayOptions,
                  commands: mpsc::Receiver<Command>, started: oneshot::Sender<()>) -> Result<PlayEnd, AirPlayError>;
}
/// The real one: Session::open, then Session::play.
pub struct SessionConnector { pub cfg: SessionConfig }
#[derive(Clone, Debug, PartialEq)]
pub struct PlayReport { pub started: Vec<String>, pub failed: Vec<(String, AirPlayError)> }
#[derive(Clone, Debug, PartialEq)]
pub enum PlayerEvent {
    Started { name: String },
    Retrying { name: String, error: AirPlayError, attempt: u32, wait: Duration },
    Ended { name: String, end: Result<PlayEnd, AirPlayError> },
}
#[derive(Clone)] pub struct Player { /* Arc<inner>: tasks by name, broadcast sender */ }
impl Player {
    pub fn new(connector: Arc<dyn Connector>) -> Self;
    /// Starts every target at once and returns when each has started or failed (START_TIMEOUT). D86's
    /// busy retries and reconnects; a play already running on a target is stopped first.
    pub async fn play(&self, targets: Vec<Target>, clip: Clip, opts: PlayOptions) -> PlayReport;
    /// Stops the named targets (every one when `names` is empty); returns the names that were playing,
    /// once each has ended or STOP_TIMEOUT has passed (then its task is aborted).
    pub async fn stop(&self, names: &[String]) -> Vec<String>;
    /// False when the target isn't playing.
    pub async fn set_volume(&self, name: &str, volume: f32) -> bool;
    pub fn playing(&self) -> Vec<String>;
    pub fn subscribe(&self) -> broadcast::Receiver<PlayerEvent>;
    /// Stops everything (STOP_TIMEOUT) and refuses new plays with ShuttingDown.
    pub async fn shutdown(&self);
}
// testing.rs (PY): FakeConnector, scripted per target name
#[derive(Clone, Debug)]
pub enum FakeStep { FailBeforeStart(AirPlayError), Start { then: FakeEnd } }
#[derive(Clone, Debug)]
pub enum FakeEnd { After(Duration, Result<PlayEnd, AirPlayError>), UntilStop, IgnoreStop }
pub struct FakeConnector { /* steps by name, calls, received commands */ }
impl FakeConnector {
    pub fn new() -> Self;
    pub fn script(&self, name: &str, steps: Vec<FakeStep>);   // used in order; the last one repeats
    pub fn calls(&self, name: &str) -> u32;
    pub fn commands(&self, name: &str) -> Vec<Command>;
}
```

### 5.12 `mock-airplay` (F0: `main.rs` in full and `lib.rs` signatures; MK: bodies)

```rust
#[derive(Clone, Debug)]
pub struct MockConfig { pub name: String, pub model: String, pub initial_volume_db: f32, pub faults: Vec<Fault> }
#[derive(Clone, Debug, PartialEq)]
pub enum Fault {
    RefusePairing(u8),       // M2 carries this TLV error code
    WrongProof,              // M4 carries a wrong proof (every time)
    WrongProofOnce,          // only on the first pairing of a connection
    BusyOnSetup(u32),        // the first n SETUPs get 453
    DropAfterPackets(u64),   // on the first session only: closes TCP and stops reading UDP after n audio packets
    SilentFeedback,          // never answers POST /feedback
    NoEventChannel,          // the first SETUP's eventPort refuses connections
    SlowResponses(Duration),
}
#[derive(Clone, Debug, PartialEq)]
pub enum MockEvent {
    Connected, InfoServed { encrypted: bool }, Paired, Setup1 { timing_port: u16 }, EventChannelConnected,
    Setup2 { ct: i64, audio_format: i64, spf: i64, shk_len: usize }, Record, Flush { seq: u16, rtptime: u32 },
    Volume(f32), Feedback, Teardown, Audio { seq: u16, timestamp: u32, first: bool }, BadAudio,
    Sync { first: bool, rtp_now: u32 }, TimingReply, RetransmitReply { seq: u16 }, Dropped,
}
impl MockEvent { pub fn to_json_line(&self) -> String }
#[derive(Clone)] pub struct MockReceiver { /* Arc */ }
impl MockReceiver {
    /// Binds 127.0.0.1:0.
    pub async fn start(cfg: MockConfig) -> anyhow::Result<Self>;
    pub fn addr(&self) -> SocketAddr;
    pub fn events(&self) -> Vec<MockEvent>;
    pub async fn wait_for(&self, pred: impl Fn(&MockEvent) -> bool, timeout: Duration) -> anyhow::Result<MockEvent>;
    /// Decrypted audio payloads in arrival order, with their sequence numbers.
    pub fn audio(&self) -> Vec<(u16, Vec<u8>)>;
    pub async fn request_retransmit(&self, first_seq: u16, count: u16) -> anyhow::Result<()>;
    pub async fn send_timing_request(&self) -> anyhow::Result<()>;
    /// Sends one request on the event channel and waits for its answer.
    pub async fn send_event(&self) -> anyhow::Result<u16 /* status */>;
    pub fn set_faults(&self, faults: Vec<Fault>);
    pub async fn close(&self);
}
```

`main.rs`: `mock-airplay --name NAME [--model MODEL] [--port PORT] [--fault SPEC]…` prints `LISTENING 127.0.0.1:<port>`, then one JSON line per event (audio events summed once per second as `{"event":"audio","packets":N}`), until stdin closes or SIGTERM. Fault specs: `refuse-pairing=2`, `wrong-proof`, `busy=2`, `drop-after=50`, `silent-feedback`, `no-event-channel`, `slow=500ms`.

### 5.13 `airplay-cli` (F0: clap definitions; CL: bodies)

```
airplay-cli discover [--timeout 3s] [--mdns-dest ADDR (hidden, tests)]
airplay-cli info <SPEAKER>                       plain /info, pairing, encrypted /info; decoded features
airplay-cli test <SPEAKER>... [--deep]           D89's self-test
airplay-cli tone <SPEAKER>... [--hz 440] [--seconds 2] [--volume 0.2]
airplay-cli play <SPEAKER>... --file FILE.wav [--volume V] [--repeat once|N|forever] [--max-duration 30s]
global: --capture FILE   -v
```

`SPEAKER` is a discovered name (any case) or `host[:port]`. Ctrl-C stops a play cleanly (FLUSH, restore, TEARDOWN). Exit status 0 on success, 1 on any failed speaker. Volumes for `tone` default to 0.2, so a test tone is never loud.

### 5.14 The plugin (F0: `config.rs` and `fake.rs` in full, `lib.rs` skeleton; PG: the rest)

```yaml
# plugins/airplay.yaml
speakers:
  - name: Kitchen            # the AirPlay name, as discovery shows it; also the entity's name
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

```rust
#[derive(Clone, Deserialize, JsonSchema)] #[serde(deny_unknown_fields)]
pub struct Config { pub speakers: Vec<SpeakerConfig>,
    #[serde(default = "d_media")] pub media_dir: String, #[serde(default = "d_volume")] pub default_volume: f32,
    #[serde(default = "d_max")] pub max_duration_mins: u32, #[serde(default = "d_rediscover")] pub rediscover_mins: u32 }
#[derive(Clone, Deserialize, JsonSchema)] #[serde(deny_unknown_fields)]
pub struct SpeakerConfig { pub name: String, #[serde(default)] pub host: Option<String>, #[serde(default)] pub volume: Option<f32> }
impl Config {
    /// 1–16 speakers; names unique and not empty, slugs unique; volumes 0–1; max_duration_mins 1–240;
    /// host is "name", "name:port", "ip" or "ip:port" with port 1–65535.
    pub fn validate(&self) -> Result<(), String>;
}
pub fn entity_id(name: &str) -> EntityId;   // media_player.<slugify(name)>

#[async_trait]
pub trait Speakers: Send + Sync + 'static {
    async fn discover(&self, timeout: Duration) -> Result<Vec<SpeakerInfo>, AirPlayError>;
    async fn resolve(&self, host: &str) -> Result<SocketAddr, AirPlayError>;   // port 7000 unless given
    async fn load_clip(&self, path: &Path) -> Result<Clip, ClipError>;          // spawn_blocking inside
    async fn play(&self, targets: Vec<Target>, clip: Clip, opts: PlayOptions) -> PlayReport;
    async fn stop(&self, names: &[String]) -> Vec<String>;
    async fn set_volume(&self, name: &str, volume: f32) -> bool;
    async fn self_test(&self, target: Target, deep: bool) -> Result<SelfTestReport, AirPlayError>;
    fn subscribe(&self) -> broadcast::Receiver<PlayerEvent>;
    async fn shutdown(&self);
}
/// fake.rs (F0 in full): scripted discover results, a host → address map, a path → clip map,
/// play reports by target, recorded calls, and a broadcast sender for PlayerEvents.
pub struct FakeSpeakers { /* … */ }
#[derive(Default)] pub struct Airplay { /* … */ }
impl Airplay { pub fn with_test_speakers(speakers: Arc<dyn Speakers>) -> Self }
#[async_trait] impl Integration for Airplay { /* domain "airplay"; bodies: PG */ }
```

---

## 6. Wave 0

### F0: Contracts and skeletons

- **Owns:** the [F0] files in §5.2.
- **Steps:**
  1. The workspace changes in §5.1; `cargo tree -d`; `cargo deny check`.
  2. `lar-hap`: `lib.rs` and `tlv8.rs` in full; `N_3072` copied from RFC 5054 appendix A; every other module with its §5.3 signatures and `todo!()` bodies.
  3. `lar-airplay`: `lib.rs` (including `volume_to_db` and `SenderIdentity::random`) and `consts.rs` in full; every other module with its signatures.
  4. `tools/mock-airplay`: `main.rs` in full, `lib.rs` signatures. `tools/airplay-cli`: the clap definitions and `todo!()` per subcommand.
  5. `plugins/airplay`: `config.rs`, `fake.rs` and `entity_id` in full; the rest of `lib.rs` with `todo!()`.
  6. `crates/lar`: the `airplay` feature and the `plugins.rs` entries.
  7. Prove the dev-dependency cycle (§5.1) with one test in `crates/lar-airplay/tests/cycle.rs` that starts a `MockReceiver` (ignored until MK, but it must compile).
- **Tests:**
  - TLV8: {State 1} encodes to `06 01 01`; a 300-byte salt encodes as `02 FF <255 bytes> 02 2D <45 bytes>` and decodes back to one 300-byte value; an empty value encodes as `xx 00`; a cut-short item gives `Short`; `error()` maps `07 01 02` to `Authentication` and `07 01 63` to `Other(0x63)`; `Debug` shows no value bytes.
  - `FixedRandom::new(5)` gives 5, 6, 7 on one fill of 3 bytes and 8, 9 on the next fill of 2.
  - `Key32`, `SessionKey` and `KeyPair` `Debug` show no bytes.
  - `volume_to_db`: 0.0 → −144, 0.5 → −15, 1.0 → 0, 0.25 → −22.5.
  - `SenderIdentity::random`: 17 characters, starts with `02:`, name "Lar".
  - `tests/schema.rs`: the §5.14 example parses; the defaults are `media`, 0.5, 30 and 10; `validate` rejects 0 and 17 speakers, a repeated name, two names with the same slug ("Master Bath", "master-bath"), an empty name, volumes 1.5 and −0.1, `max_duration_mins` 0 and 241, hosts `a:b:c`, `x:0`, `x:70000` and `http://x`, and an unknown field; each error names the field.
  - `entity_id("Master Bath")` is `media_player.master_bath`.
  - `FakeSpeakers`: scripted results come back; calls are recorded.
  - `airplay-cli --help` lists the five subcommands; `plugins::compiled_in()` contains `airplay`.
- **Done when:** `cargo check --workspace --all-targets --all-features` and `cargo test --workspace --all-features` pass (tests that reach a `todo!()` are `#[ignore = "until card <X>"]`, listed in the report), and `cargo deny check` is clean.
- **Size:** about 1,100 lines, mostly declarations.

### L0: Before the first sound (the orchestrator, then Jim; any time before L1)

No Lar code, nothing restarted.

1. **Fixtures (Claude alone, before wave 1; PX and DS need them).**
   - `crates/lar-airplay/tests/fixtures/info_homepod_mini.bplist`: the Kitchen HomePod's `GET /info` (§2.1), with `deviceID`, `macAddress`, `pi`, `psi`, `pk`, `senderAddress` and `txtAirPlay` replaced by fake values of the same length. Edit it as XML (`plutil -convert xml1`), then `plutil -convert binary1`, so Apple's own encoder writes the committed file. Add `info_homepod_mini.md` listing the fields PX's test checks.
   - `crates/lar-airplay/tests/fixtures/mdns/kitchen.bin` and `living_room.bin`: one raw unicast mDNS answer each. Capture them with a short Python script that uses only the standard library (run with `python3 -I`): send one PTR query for `_airplay._tcp.local` from an ordinary UDP port to 224.0.0.251:5353, and save each reply's bytes by sender address for 2 s. Replace `deviceid`, `btaddr`, `pk`, `gid`, `pi` and `psi` replaced by fake values of the same length, so the packet stays valid. Add `mdns/README.md` with the expected name, host, port, model, features, flags and acl.
2. **The Home app setting.** Jim checks Home app → Home Settings → Speakers & TV → *Allow Speaker & TV Access*: "Everyone" or "Anyone on the Same Network", with no password. (`acl=0` suggests it already is.)
3. **The siren speakers and the quiet hours.** Jim picks which HomePods sound the siren (default: all four), and when sound tests may run (L1, and the wave 6 drill).
4. **The clip.** Jim confirms that `~/Downloads/intruder.mp3` is the siren HA played, and that its converted WAV may live in the live config's `media/` folder (not in the repository).
5. **The leak siren (D92).** Jim decides whether the leak alert should also sound the siren once the leak sensors are paired. If yes, wave 6 adds one step to `leak_alert.yaml`.

---

## 7. Wave 1 (8 chunks; batch A: SR, HK, PX, RT; batch B: AU, DS, PG, PY)

### SR: SRP and transient pairing

- **Needs:** F0. **Owns:** `lar-hap` `srp.rs` and `pairing.rs` (bodies), `tests/srp.rs`, `tests/pairing.rs`, `tests/fixtures/srp/*`.
- **Build:** §5.3 with `crypto-bigint` 0.7 (`BoxedUint`, and `BoxedMontyForm`/`BoxedMontyParams` for modular exponentiation) and `ring::digest::SHA512`. The formulas (HAP spec; fast-srp `src/srp.ts`):
  - k = H(N ‖ PAD(g)); x = H(s ‖ H(I ‖ ":" ‖ P)); v = g^x; A = g^a; B = (k·v + g^b) mod N
  - u = H(PAD(A) ‖ PAD(B)); client S = (B − k·g^x)^(a + u·x) mod N; server S = (A·v^u)^b mod N; K = H(PAD(S))
  - M1 = H(H(N) xor H(g) ‖ H(I) ‖ s ‖ A ‖ B ‖ K); M2 = H(A ‖ M1 ‖ K)

  PAD means left-padded with zeros to 384 bytes. **Match fast-srp's HAP vectors exactly, and say in your report which values you pad in each step** (it matters about 1 time in 256; D81's retry covers the rest). The exponent a + u·x is not reduced mod N: compute it with a wide enough `BoxedUint`. Reject B (and A on the server) when it is 0 mod N or longer than 384 bytes. Compare proofs in constant time (`ring::constant_time` or a hand-written XOR fold).
  - Pairing messages: M1 = {Method 0, State 1, Flags 0x10}, in that order (pyatv). M2 = {State 2, Salt, PublicKey}. M3 = {State 3, PublicKey A, Proof M1}. M4 = {State 4, Proof M2}. An Error item in M2 or M4 gives `Refused(code)`. A message with the wrong State gives `OutOfOrder`.
- **Tests:**
  1. fast-srp's HAP vectors (`src/test/hap_test_data.ts` and `test_hap_vectors.ts` at `e3c2c85d8fff`; copy the hex into `tests/fixtures/srp/hap_vectors.txt` with the source and MIT notice in its header): with I = "alice", P = "password123", the given s, a and b, every one of k, x, v, A, B, u, S, K and M1 matches; M2 = H(A ‖ M1 ‖ K) checks on both sides.
  2. `N_3072` matches RFC 5054 appendix A (an independent hex copy in the test).
  3. Client and server with random a and b agree on K; the server's M2 verifies on the client.
  4. A wrong password: `verify_client` gives `BadProof`.
  5. B = 0, B = N, and a 385-byte B give `BadPublic` or `Length`; a 383-byte B (a leading zero dropped) is accepted.
  6. `TransientClient::m1()` is exactly `00 01 00 06 01 01 13 01 10`.
  7. A full client ↔ server exchange through the TLV8 bytes gives the same K; M3's PublicKey goes out as 255 + 129 bytes.
  8. An M2 with `07 01 02` gives `Refused(Authentication)`; an M4 with a changed proof gives `BadProof`; `finish` before `m3` gives `OutOfOrder`; a server sent a wrong M1 proof answers M4 with Error 0x02 and no key.
  9. `Debug` of `SrpClient`, `SrpClientProof`, `SrpServer`, `TransientClient` and `TransientServer` shows no key bytes.
  10. `#[ignore] srp_speed` (run it with `--release` once and report): `SrpClient::new` plus `process` takes under 100 ms on the M1. If it is slower, report the number; the orchestrator decides.
- **Size:** about 600 lines plus vectors.

### HK: HKDF and the ChaCha20-Poly1305 framing

- **Needs:** F0. **Owns:** `lar-hap` `kdf.rs` and `cipher.rs` (bodies), `tests/kdf.rs`, `tests/cipher.rs`, `tests/fixtures/hkdf/*`.
- **Build:** §5.3 with `ring::hkdf` (`HKDF_SHA512`, a 32-byte output) and `ring::aead` (`CHACHA20_POLY1305`, `LessSafeKey`).
- **Tests:**
  1. HKDF-SHA-512 against `tests/fixtures/hkdf/sha512.txt`: write a 10-line Python script that uses only the standard library (`hmac` and `hashlib`, run with `python3 -I`), put the script and its output in the fixture file, and test at least: a 64-byte IKM of 0x00..0x3F with `Control-Salt`/`Control-Write-Encryption-Key`, the same with `Control-Read-Encryption-Key`, `Events-Salt`/`Events-Read-Encryption-Key`, and an empty salt.
  2. `derive_pair` puts the write info's key in `write` and the read info's in `read`.
  3. RFC 8439 §2.8.2's AEAD vector through `seal` with its 12-byte nonce: the exact ciphertext and tag; `open` gives the plaintext back; one flipped bit in the ciphertext, the tag or the AAD gives `Auth`.
  4. `nonce(1)` is `00 00 00 00 01 00 00 00 00 00 00 00`; `nonce(0x0102)` is `00 00 00 00 02 01 00 …`.
  5. `CounterCipher`: counters 0, 1, 2 for three seals; a failed `open` doesn't move the counter.
  6. `FramedSession`: 0 bytes → nothing; 1,024 bytes → one frame of 2 + 1,024 + 16; 1,025 bytes → frames of 1,024 and 1; the length prefix is little-endian; two sessions with mirrored keys round-trip 5,000 bytes; pushing the wire bytes one at a time works; a changed tag gives `Auth`; an incoming length over 1,024 gives `FrameTooLong`.
  7. `Debug` of `KeyPair`, `CounterCipher` and `FramedSession` shows no key bytes.
- **Size:** about 350 lines.

### PX: The binary plist

- **Needs:** F0 and L0 step 1. **Owns:** `plist.rs` (bodies), `tests/plist.rs`, `tests/fixtures/plist/*`.
- **Build:** §5.5 from the format notes in Apple's `CFBinaryPList.c` (cite it): the header `bplist00`, the object table, the offset table, the 32-byte trailer. Integers of 1, 2, 4 or 8 bytes (8-byte ones are signed); a 16-byte integer decodes when it fits `i64`, otherwise it is an error. ASCII strings as type 0x5, others as UTF-16BE (0x6). Lengths of 15 or more use the extra integer object. Writing uses the smallest integer, reference and offset sizes. The decoder caps depth (32), object count (65,536) and every offset, and detects cycles.
- **Fixtures:** write each expected value as an XML plist, convert it with `plutil -convert binary1`, and commit both files, so Apple's encoder makes the binary.
- **Tests:**
  1. Each fixture decodes to its expected `Value`: integers 0, 255, 256, 65,535, 65,536, 2³², −1, `i64::MIN`, `i64::MAX`; reals 0.5 and −10.03433132171631; true and false; ASCII and "Küche ☕"; data of 0, 14, 15 and 300 bytes; a dict of 20 keys; an array of 300 items (2-byte references); nesting 5 levels deep.
  2. L0's `info_homepod_mini.bplist`: `model` "AudioAccessory5,1", `features` 4,338,492,358,388,599,296, `statusFlags` 525,316, `initialVolume` ≈ −10.034, `supportedFormats.audioStream` 21,235,712, `supportedFormats.bufferStream` negative, 34 entries in `supportedAudioFormatsExtended.bufferStream`.
  3. Every fixture value round-trips through `to_bplist` and `from_bplist`.
  4. On macOS only (`#[cfg(target_os = "macos")]`): the SETUP bodies of §2.2 steps 5 and 7, written by `to_bplist`, pass through `plutil -convert xml1 -o - -` and come back with the same keys and values.
  5. Errors: not starting with `bplist00`; a cut-off trailer; an offset past the end; an array that contains itself (`Cycle`); 40 nested arrays (`TooDeep`); a trailer claiming 10⁹ objects (`TooMany`); bad UTF-16.
  6. 10,000 inputs from `FixedRandom` (random bytes after a valid header and trailer) never panic.
- **Size:** about 600 lines plus fixtures.

### RT: RTSP and RTP

- **Needs:** F0. **Owns:** `rtsp.rs`, `rtp.rs` (bodies), `tests/rtsp.rs`, `tests/rtp.rs`.
- **Build:** §5.5. Header names compare without regard to case. A message with no `Content-Length` has no body. Layouts from pyatv `protocols/raop/packets.py` (big-endian fields) and `timing.py`.
- **Tests:**
  1. `Request::new("SETUP", "rtsp://192.168.68.86/123", "RTSP/1.0")` with `CSeq: 3` and a 5-byte body encodes to the exact bytes, with `Content-Length: 5` and `\r\n` line ends.
  2. `parse_response`: a whole response; one split over 3 calls (`Ok(None)` until it is complete); two responses back to back (bytes used = the first's length); no body; a body by `Content-Length`; a 20 KiB header block → `TooLarge`; a 2 MiB `Content-Length` → `TooLarge`; `HTTP/1.1 200 OK` and `RTSP/1.0 453 Not Enough Bandwidth` both parse; a bad status line → `Malformed`.
  3. `parse_request` reads an event-channel request (`POST /command RTSP/1.0` with `CSeq` and a body).
  4. `header("cseq")` finds `CSeq`.
  5. `AudioHeader{first: true, seq: 0x0102, timestamp: 66_150, ssrc: 0xAABBCCDD}` encodes to `80 E0 01 02 00 01 02 66 AA BB CC DD`; with `first: false` the second byte is `60`.
  6. `SyncPacket` encodes to `90 D4 00 07 …` (first) and `80 D4 00 07 …`, with the four fields in order.
  7. A timing request built by hand (`80 D2 00 07`, 4 zero bytes, then three NTP times) decodes; `timing_reply` gives `80 D3 00 07`, the request's send time as the reference, and "now" twice.
  8. `RetransmitRequest` decodes from `80 D5 00 01 12 34 00 03`; `retransmit_reply` of a 20-byte packet whose bytes 2–3 are `12 34` gives `80 D6 12 34` followed by the packet.
  9. `NtpTime::from_unix(1.5 s)` has seconds 0x83AA7E81 and fraction 0x80000000; `add_frames(44_100, 44_100)` adds exactly one second.
  10. `kind` for each type, with and without the marker bit; every decoder rejects input one byte too short.
- **Size:** about 500 lines.

### AU: WAV clips and the packetizer

- **Needs:** F0. **Owns:** `audio.rs` (bodies), `tests/audio.rs`, `tests/fixtures/wav/*`.
- **Build:** §5.6 and D83. RIFF/WAVE: walk the chunks, skip any that isn't `fmt ` or `data` (`FLLR`, `LIST` and others), honour the pad byte after an odd-sized chunk; accept format 1 (PCM) and 0xFFFE (WAVE_FORMAT_EXTENSIBLE with the PCM sub-format); 16-bit only; 1 or 2 channels; 44,100 Hz only. A `data` chunk that claims more bytes than the file has: use the whole frames that are there. `Unsupported` messages name the problem and give `afconvert -f WAVE -d LEI16@44100 -c 2 in.mp3 out.wav` and `ffmpeg -i in.mp3 -ar 44100 -ac 2 -sample_fmt s16 out.wav`. Samples go out big-endian while `PCM_BIG_ENDIAN` is true.
- **Fixtures** (small; made on the Mac and committed): `afconvert` of a short `say` output to 16-bit 44.1 kHz stereo (it has an `FLLR` chunk), the same in mono, at 22,050 Hz, as 24-bit and as 32-bit float; a hand-built extensible-format file; one with a `LIST` chunk before `data`; one with an odd-sized chunk.
- **Tests:**
  1. The stereo and mono fixtures load with the right frame count; the extensible one loads; the `LIST` and odd-chunk ones load.
  2. 22,050 Hz, 24-bit and float give `Unsupported`, whose text contains `afconvert`; a non-RIFF file gives `NotWav`; a header claiming 121 s gives `TooLong(121)`; zero frames gives `Empty`; random bytes never panic.
  3. A stereo clip of samples 1, −2, 3, −4, …: `payload(0)` starts `00 01 FF FE 00 03 FF FC`.
  4. A mono clip plays each sample on both channels.
  5. A clip of 500 frames, `Once`: 2 packets; packet 1 holds frames 352–499, then zeros.
  6. The same clip, `Times(2)`: 3 packets (1,000 frames); packet 1 runs over the seam without a gap (frames 352–499, then 0–203).
  7. `Forever`: `packets()` is None and `payload(1_000_000_000)` works.
  8. `tone(440, 1000)`: 44,100 frames; the peak is within 0.5 dB of −12 dBFS; the first and last 5 ms ramp. `silence(1000)` is all zeros.
  9. A cloned clip shares its samples (`Arc::ptr_eq` through a test helper); `Debug` doesn't print samples.
- **Size:** about 450 lines plus fixtures.

### DS: mDNS discovery

- **Needs:** F0 and L0 step 1. **Owns:** `discovery.rs` (bodies), `tests/discovery.rs`.
- **Build:** §5.7 and D84. DNS message format from RFC 1035 (with compression pointers), mDNS from RFC 6762 (§6.7 for legacy unicast; ignore the cache-flush bit in the class field), service records from RFC 6763. A TXT entry without `=` has an empty value. Loop guard: at most 128 pointer jumps per name, and a pointer must point backwards. Labels are at most 63 bytes and names at most 255. Answers from several packets are merged by instance name. If a speaker's SRV, TXT or A record is missing after the first 1.5 s, send one direct query for it. Bind the socket to 0.0.0.0:0.
- **Tests:**
  1. `query("_airplay._tcp.local")` gives the exact bytes (12-byte header with one question, the name, type 12, class 1).
  2. L0's `kitchen.bin` and `living_room.bin` give `SpeakerInfo`s that match `mdns/README.md`.
  3. `parse_features("0x4A7FCA00,0x3C356BD0")` = 0x3C356BD04A7FCA00; `"0x4A7FCA00"` alone works; `"zz"` gives None.
  4. `usable()`: the HomePod fixture is Ok; flags 0x8 → a reason containing "PIN"; 0x80 → "password"; `acl=1` → "only people who share this home"; without bits 43 and 48 → "doesn't support pairing without a PIN".
  5. A pointer loop, a forward pointer, a 64-byte label and a cut-off record are errors; 1,000 `FixedRandom` inputs never panic.
  6. `speakers()` joins records whose names differ only in case.
  7. `discover_via` with a fake responder on 127.0.0.1 that answers each of the 3 sends; one device's answer comes in two packets (PTR first, then SRV, TXT and A): two merged speakers. A silent responder gives an empty list after the timeout.
  8. `#[ignore] discover_live` prints what is on the network.
- **Size:** about 600 lines.

### PG: The plugin

- **Needs:** F0. **Owns:** `plugins/airplay/src/lib.rs` (bodies), `src/actions.rs`, `src/real.rs`, `src/plugin_tests.rs`.
- **Build:**
  - `setup` validates the config and declares one `media_player` per speaker, the entity actions `media_player.play_media`, `media_player.media_stop` and `media_player.volume_set`, and the actions `airplay.self_test` and `airplay.discover`.
  - `run` discovers at start-up and every `rediscover_mins`, publishes D85's states and attributes, turns `PlayerEvent`s into state changes, keeps health (`Ok` "4 speakers ready"; `Degraded` naming each missing, unusable or failing speaker with its reason; `Down` "no speaker reachable"), and on cancellation calls `shutdown` and returns within 3 s.
  - **Availability:** a speaker with `host:` is `idle` unless its last connection failed with `Unreachable`. One without `host:` is `unavailable` after it has been missing from 2 discoveries in a row.
  - **`play_media`:** `media_content_id` is required: `builtin:tone`, `builtin:silence`, or a relative path inside `media_dir` (no `..`, not absolute). `volume`: from the data, else the level stored by `volume_set` (`kv` key `volume:<slug>`), else the speaker's `volume`, else `default_volume`. `repeat`: `once` (the default), an integer 1–1,000, or `forever`. `max_duration` in seconds, at most (and by default) `max_duration_mins`. The clip is loaded once for all targets. The result is `{"started": [entity ids], "failed": {"<entity id>": "<reason>"}}`; it is an action error when nothing started.
  - **`media_stop`** gives `{"stopped": [...]}`. **`volume_set`** (`volume_level` 0–1) stores the level, updates the attribute, and calls `set_volume` when playing. **`self_test`** (`deep`, default false; `entity_id` optional, default every speaker) gives `{"ok": [...], "failed": {...}, "reports": {...}}`, never errors while at least one speaker is configured, and updates health. **`discover`** gives the table: name, model, OS version, address, and "usable" or the reason.
  - `real.rs` wraps `lar_airplay` (a `Player` over `SessionConnector`, discovery, `tokio::net::lookup_host`, `spawn_blocking(Clip::load)`). The sender identity comes from `kv` (`sender_device_id`), or is made and saved on first use. E tests it.
- **Tests** (`FakeSpeakers`, `FakeBackend`, paused time):
  1. Setup declares 4 entities, 3 entity actions and 2 other actions.
  2. Discovery finds 3 of 4 speakers: three are `idle` with model, OS version and address; the fourth stays `unavailable` after the second miss; health is `Degraded` "Master Bath not found on the network". The next discovery finds it: `idle`, health `Ok`.
  3. A speaker with `host:` stays `idle` when discovery misses it, and its address comes from `resolve(host)`.
  4. `play_media` with `builtin:tone` on 2 speakers: `play` gets 2 targets with their addresses and `PlayOptions` as expected; the result lists both as started; `Started` events make them `playing`, `Ended` makes them `idle`.
  5. Volume order: data, then stored, then the speaker's, then the default.
  6. `repeat`: `forever` → `Forever`, 3 → `Times(3)`, missing → `Once`; 0, 1,001 and "always" are errors naming `repeat`. `max_duration`: missing → 30 min; 60 → 60 s; over the limit → error.
  7. `intruder.wav` loads `<config dir>/media/intruder.wav`; `../secrets.yaml` and `/etc/passwd` are errors and `load_clip` is never called; a load error is returned with its text.
  8. One target fails with `Busy`: it is under `failed`, its entity gets `last_error`, health names it.
  9. Every target fails: the action errors with each reason.
  10. `media_stop` calls `stop` with the names and returns them.
  11. `volume_set` when idle stores the level and updates `volume_level` without calling `set_volume`; when playing, it calls `set_volume`.
  12. `self_test` with all speakers fine, and with one failing (health `Degraded` naming it); `deep: true` is passed through.
  13. `discover` returns the table with each reason.
  14. A target that isn't one of this plugin's entities is an error.
  15. A `Retrying` event sets `last_error` and keeps `playing`.
  16. Cancellation calls `shutdown`, and `run` returns within 3 s.
  17. A restart (a new plugin on the same backend) keeps the stored volumes and the sender id.
- **Size:** about 800 lines.

### PY: The player

- **Needs:** F0. **Owns:** `player.rs`, `testing.rs` (bodies), `tests/player.rs`.
- **Build:** §5.11, D86 and D88. One task per target (`tokio::spawn`), tracked by name; the `Player` owns them. The reconnect wait goes back to 1 s once a session has played for 60 s. `SessionConnector` is about 10 lines over `Session` (SE tests it with the mock).
- **Tests** (`FakeConnector`, paused time):
  1. Two targets start: both under `started`; two `Started` events; both started at the same instant (not one after the other).
  2. A target busy twice, then fine: started after 2 s, with two `Retrying` events.
  3. Busy three times: `failed` with `Busy`.
  4. `Unreachable`: `failed` at once, no retry.
  5. A target that never starts: `failed` with `Timeout("start")` at 10 s, and its task is gone.
  6. `Once`, the connector ends `Finished`: `Ended` with `Ok(Finished)`; `playing()` is empty.
  7. `Forever` with errors after starting: reconnects after 1, 2, 4, 8, 16, 30, 30 s; each one calls the connector again.
  8. `max_duration` 60 s with `Forever`: a `Stop` at 60 s, then `Ended` with `Ok(TimedOut)`.
  9. `stop(["a"])` stops only "a"; `stop([])` stops all; each returns within 2 s.
  10. A connector that ignores `Stop`: `stop` returns after 2 s and the task is aborted.
  11. A new play on a playing target: the old one gets `Stop` before the new one starts.
  12. `set_volume` on a playing target delivers `SetVolume`; on an idle one it returns false.
  13. `shutdown` stops everything; a later `play` fails every target with `ShuttingDown`.
- **Size:** about 600 lines.

---

## 8. Wave 2 (3 chunks: CN, ST, MK), then the A1 check

### CN: The connection and pairing

- **Needs:** SR, HK, RT, PX. **Owns:** `conn.rs` (bodies), `tests/conn.rs`.
- **Build:** §5.8 and §2.2 steps 2–4. Pair-setup requests: `POST /pair-pin-start`, then two `POST /pair-setup`, over HTTP/1.1 with `User-Agent: AirPlay/320.20`, `X-Apple-HKP: 4` and `Content-Type: application/octet-stream`. `TransientClient::m3` runs in `spawn_blocking` (move the client and an `Arc<dyn Random>` in, get both back). After M4, wrap the stream in a `FramedSession` with `derive_pair(K, CONTROL_SALT, CONTROL_WRITE, CONTROL_READ)`. Keep K for `event_keys`, which uses `derive_pair(K, EVENTS_SALT, EVENTS_READ, EVENTS_WRITE)` (reversed, §2.2 step 6). `CSeq` starts at 0. Map errors as in §5.4: connect failure or timeout → `Unreachable`; `PairingError::Refused` → `PairingRefused(name)`; `BadProof` twice → `Pairing`; 453 → `Busy`; other non-2xx → `Status`; no answer → `Timeout("response to <METHOD>")`; end of stream → `Closed`; parse errors → `Protocol`.
- **Tests** (a scripted peer in the test, built from `TransientServer`, `FramedSession` and the RT codecs: over `TcpListener` on 127.0.0.1 with real time, or over `duplex` with paused time for timeouts):
  1. `connect`, then a plain `info()` gives the peer's plist.
  2. `pair_transient`: the peer sees `/pair-pin-start` and two `/pair-setup` with the three headers; afterwards an encrypted `info()` works.
  3. Every request carries `CSeq` 0, 1, 2, …, the `User-Agent`, `DACP-ID`, `Active-Remote` and `Client-Instance` (= `DACP-ID`).
  4. A peer that answers M2 with Error 0x02: `PairingRefused`, after exactly 2 tries (the D81 retry).
  5. A wrong proof once, then a right one: pairing succeeds on the second try.
  6. 453 → `Busy`; 500 to SETUP → `Status { method: "SETUP", status: 500 }`.
  7. No answer within `ConnTiming::response` (duplex, paused time) → `Timeout`.
  8. The peer closes → `Closed`.
  9. A response split over many writes and several encrypted frames parses.
  10. A request from the peer while ours waits gets `200 OK` with its `CSeq`, and ours still completes.
  11. `event_keys()` equals `derive_pair(K, "Events-Salt", "Events-Read-Encryption-Key", "Events-Write-Encryption-Key")`.
  12. `#[ignore] pair_live` (silent): `AIRPLAY_HOST` → connect, plain `/info`, pair, encrypted `/info`; prints the model, `sourceVersion` and the time each step took.
- **Size:** about 500 lines.

### ST: The streaming core

- **Needs:** RT, AU, HK. **Owns:** `stream.rs` (bodies), `tests/stream.rs`.
- **Build:** §5.9 and D91. The packet index of a retransmitted sequence number is found from the first sequence number and the number of packets sent (sequence numbers wrap at 65,536). No backlog is kept.
- **Tests** (no I/O, no clock: `elapsed` is passed in):
  1. `due(0)` gives packet 0: second byte 0xE0, `first_seq`, timestamp 66,150 and the SSRC.
  2. `due(1 s)` is capped at 32 packets; calling it again catches up to packet 125 (the last one due by 1 s).
  3. Each packet decrypts with the key, `nonce(<tail counter>)` and AAD = header bytes 4–11, and equals `Packetizer::payload(n)`.
  4. The tail counter goes 0, 1, 2, …; timestamps go up by 352.
  5. Sequence numbers wrap from 65,535 to 0; timestamps wrap at 2³².
  6. A 1,000-frame clip played `Once`: 3 audio packets, then 188 packets of silence (66,150 / 352, rounded up), then `finished()`, and `next_due()` is None.
  7. `Forever` never finishes; `due(1 hour)` still gives at most 32.
  8. `sync()`: the first starts 0x90, later ones 0x80; `rtp_now` = the next packet's timestamp; `rtp_minus_latency` = `rtp_now − 66,150`; `ntp` = `start_ntp` plus exactly 1 s after 44,100 frames.
  9. `on_control` with a retransmit request for 3 recent packets: 3 replies, `80 D6`, then each packet with the same header, which decrypts to the same payload under a new counter. A sequence number from more than 1,024 packets ago, and random bytes, get no reply.
  10. `timing_reply` on a request gives the exact reply bytes; on anything else, None.
  11. A sample of 0x1234 goes out as `12 34`.
- **Size:** about 500 lines.

### MK: The mock HomePod

- **Needs:** SR, HK, RT, PX. **Owns:** `tools/mock-airplay/src/lib.rs` (bodies), `src/receiver.rs`, `src/udp.rs`, `tests/mock.rs`.
- **Build:** §5.12. It plays the receiver's side of §2.2: plain and encrypted `GET /info` (a plist with `name`, `model`, `initialVolume`, `features`, `statusFlags`); `/pair-pin-start`; `/pair-setup` through `TransientServer` (PIN 3939; its keys mirror the sender's: it writes with `Control-Read-Encryption-Key`); the first `SETUP` opens an event listener and answers `eventPort`; the second opens UDP data and control sockets and answers `streams[0].dataPort` and `controlPort`; `RECORD`, `FLUSH`, `SET_PARAMETER` (`volume: <dB>`), `POST /feedback` and `TEARDOWN` answer 200. UDP audio is decrypted with `shk` and recorded. It sends a timing request to the sender's timing port every second, and on demand a retransmit request to the sender's control port. Every `Fault` behaves as its comment says. `main.rs` (F0) prints the events.
- **Tests** (the sender is the test itself: `TransientClient`, `FramedSession` and the codecs, without `conn`, `stream` or `session`):
  1. Plain `/info` gives the configured name and model.
  2. Pairing gives `Paired`, and the encrypted `/info` gives `InfoServed { encrypted: true }`.
  3. The first `SETUP` answers `eventPort`; the event channel accepts a connection with the event keys; `send_event` gets 200 from a test that answers.
  4. The second `SETUP` answers both ports and records `ct` 1, `audioFormat` 0x800, `spf` 352 and a 32-byte `shk`.
  5. Sealed audio packets are decrypted and recorded in order; a packet with a bad tag gives `BadAudio`.
  6. `SET_PARAMETER` with `volume: -15.000000` gives `Volume(-15.0)`; `RECORD`, `FLUSH` (with `RTP-Info`), `/feedback` and `TEARDOWN` give their events.
  7. `request_retransmit` reaches the test's control socket as the right bytes, and a reply is recorded.
  8. Timing requests reach the test's timing socket, and a reply is recorded.
  9. Each `Fault`: `RefusePairing(2)`, `WrongProof`, `WrongProofOnce`, `BusyOnSetup(2)` (two 453s, then 200), `DropAfterPackets(10)`, `SilentFeedback`, `NoEventChannel`, `SlowResponses(300 ms)`.
  10. The binary prints `LISTENING 127.0.0.1:<port>` and JSON event lines, and exits on SIGTERM.
- **Size:** about 800 lines.

### A1: The silent pairing check (the orchestrator, after CN merges)

For each HomePod: `AIRPLAY_HOST=<name>.local cargo test -p lar-airplay --test conn pair_live -- --ignored --nocapture`. Record in §2.1 whether pairing and the encrypted `GET /info` worked, and the times. No sound plays. **If pairing is refused,** check L0 step 2 with Jim before going on. **If the encrypted `GET /info` fails** while pairing works, change the light self-test (D89) to end after pairing, and tell SE.

---

## 9. Wave 3 (1 chunk: SE)

### SE: The session and the self-test

- **Needs:** CN, ST, MK. **Owns:** `session.rs` (bodies), `tests/session.rs`.
- **Build:** §5.10 and §2.2 steps 2–12, in pyatv's order:
  - **`open`:** connect, plain `info()` (remember `initialVolume`), `pair_transient`. Bind the timing and control UDP sockets on the connection's local IP, port 0. The first `SETUP` (body from §2.2 step 5, with D90's identity). Connect the event channel (`event_keys`, up to `event_connect_tries` attempts `event_retry` apart), and answer every request on it with 200 as in §2.2 step 6. The second `SETUP` with a random 32-byte `shk` from the session's `Random`, and `streamConnectionID` = the session id. Remember `dataPort` and `controlPort`.
  - **`play`:** start the timing responder, the sync loop (`sync_every`) and the feedback loop (`feedback_every`; `feedback_misses` failures in a row end the play with `Timeout("feedback")`). Send `RECORD`, then `FLUSH` (`Range: npt=0-`, `Session`, `RTP-Info` from the streamer), then the volume when `opts.volume` is set. Stream with `Streamer::due` on a timer every 3 packets' worth (D91), answer the control port with `on_control`, apply `Command`s, and send `started` after the first packet. At the end, on `Stop`, or on an error: restore `initialVolume` (D87), then `FLUSH` and `TEARDOWN` (the `Session` value from the `SETUP` response if it had one, otherwise 0), all within `STOP_TIMEOUT`, then close everything. A closed TCP connection ends the play with `Closed`.
  - **`self_test`:** D89. Light: connect, plain `info()`, pair, encrypted `info()`, close; no `SETUP`. Deep: `open`, then `play` of `Clip::silence(1000)` with volume 0.0.
- **Tests** (`MockReceiver`, real time, short `SessionTiming`):
  1. `open`: the mock sees `Connected`, `InfoServed { encrypted: false }`, `Paired`, `Setup1` with our timing port, `EventChannelConnected` and `Setup2` (`ct` 1, `audioFormat` 0x800, `spf` 352, 32-byte `shk`).
  2. `play` of a 300 ms tone, `Once`, volume 0.5: `Record`, `Flush`, `Volume(-15.0)`, then every packet the streamer makes, decrypted equal to the packetizer's payloads; `started` comes after the first `Audio`; the play ends `Finished` with `Volume(<initial>)` and `Teardown` last. The whole test takes under 3 s.
  3. A `Stop` part-way: `Flush`, the volume restore and `Teardown` within 1 s; `Stopped`.
  4. `SetVolume(0.0)` part-way: `Volume(-144.0)`.
  5. Sync packets about once per `sync_every`; the first has 0x90.
  6. The mock's timing request gets a reply; its retransmit request gets the right payload back.
  7. Feedback about once per `feedback_every`.
  8. `BusyOnSetup(1)`: `open` fails with `Busy`. `RefusePairing(2)`: `PairingRefused`. `DropAfterPackets(20)`: `play` ends with `Closed`. `SilentFeedback`: `Timeout("feedback")`. `NoEventChannel`: `open` fails after `event_connect_tries` tries.
  9. Light `self_test`: `Paired` and an encrypted `InfoServed`, and no `Setup1`; the report has the model. Deep: `Setup1`, `Setup2`, `Record`, about 1 s of audio at `Volume(-144.0)`, `Teardown`.
  10. Dropping a playing future doesn't panic, and the mock sees the TCP connection close.
  11. `SessionConnector` (PY's) plays through to `Finished` against the mock.
  12. `#[ignore] play_live` (L1 only, D93): `AIRPLAY_HOST`, a 2 s 440 Hz tone at volume 0.15. `#[ignore] self_test_live` (silent): the light test.
- **Size:** about 700 lines.

---

## 10. Wave 4 (1 chunk: CL)

### CL: `airplay-cli`

- **Needs:** SE, DS, PY. **Owns:** `tools/airplay-cli/src/discover.rs`, `info.rs`, `play.rs`, `target.rs`, `capture.rs`, `tests/cli.rs`.
- **Build:** §5.13. `target.rs` turns `SPEAKER` into a `Target`: `host[:port]` directly; otherwise a discovery, then the name match without regard to case (an unknown name lists the names found). `discover` prints a table: name, model, software, address, and "usable" or the reason. `info` prints the decoded features (AirPlay 2, transient pairing, PIN, password, `acl`) and the pairing result. `tone` and `play` go through a `Player` over `SessionConnector`, so they behave like the plugin; Ctrl-C (`tokio::signal::ctrl_c`) calls `stop([])`. **`--capture FILE`** writes one line per event: each RTSP request and response after decryption (plist bodies as readable key = value lines, pairing bodies as TLV tags and lengths only, `shk` as `<32 bytes>`), and one `udp` line per 100 audio packets and per timing, sync or retransmit packet. L1 uses it for a fixture.
- **Tests** (the binary from `env!("CARGO_BIN_EXE_airplay-cli")`, against `MockReceiver`s started in the test):
  1. `info 127.0.0.1:<port>` prints the model and "pairing: ok".
  2. `test` (light) and `test --deep` succeed; against `RefusePairing(2)` the exit status is 1 and the message mentions "Allow Speaker & TV Access".
  3. `tone <mock1> <mock2> --seconds 1 --volume 0.2`: both mocks get audio, `Volume(-24.0)` and `Teardown`; exit 0.
  4. `play --file <AU's stereo fixture> --repeat 2`: the audio packet count matches two plays plus the latency padding.
  5. `play --repeat forever`, then SIGINT: both mocks see `Teardown` within 2 s; exit 0.
  6. `--capture`: the file has a line for each method, `shk` shows as `<32 bytes>`, and the real `shk` bytes (from the mock) appear nowhere in it.
  7. `discover --mdns-dest <fake responder> --timeout 1s` prints two speakers; with a silent responder it prints "no speakers found", exit 0.
  8. An unknown speaker name lists the found names; a 22,050 Hz WAV prints the `afconvert` command.
- **Size:** about 500 lines.

---

## 11. Wave 5 (E, and L1 with Jim)

### E: End to end, CI, footprint and docs

- **Needs:** every agent card merged.
- **Owns:** `crates/lar/tests/airplay_e2e.rs`, the live-config files in §5.2, `dev/ci-config/**`, `.github/workflows/ci.yml`, `budgets.toml`, the Phase 6 section of `bench/BASELINE.md`, `docs/airplay.md`.
- **End-to-end test** (real time, under 60 s), modelled on `zwave_e2e.rs`: two `mock-airplay` processes ("Kitchen" and "Master"), `mock-ntfy`, and a config with the plugin (both speakers by `host: 127.0.0.1:<port>`, `rediscover_mins: 0`), the two siren scripts and the self-test automation.
  1. Start the real binary; wait for `READY`; `lar status` shows `airplay` ok; `lar states` shows two `media_player`s `idle`.
  2. `lar call media_player.play_media` on both with `builtin:tone` and volume 0.2: both mocks print audio events within 3 s; both entities turn `playing`.
  3. `lar call media_player.media_stop`: both mocks print `teardown` within 2 s; both entities `idle`.
  4. `lar call script.homepod_siren` with a 5 s WAV made by the test, looping: audio on both; the "Master" mock started with `drop-after=50` reconnects and plays on (D86); `homepod_siren_stop` ends both.
  5. The self-test automation, run by hand (`lar run airplay_self_test`) while one mock is down: `mock-ntfy` gets a priority-4 message naming it.
  6. SIGTERM while playing: both mocks print `teardown` and Lar exits 0 within 5 s.
- **Live config:** `plugins/airplay.yaml` with the four HomePods by name; `scripts/homepod_siren.yaml` (`media_player.play_media`, `media_content_id: intruder.wav`, `repeat: forever`, `volume: 1.0`, `max_duration: 1800`, on L0 step 3's speakers) and `scripts/homepod_siren_stop.yaml`; `automations/airplay_self_test.yaml` (03:30, `airplay.self_test` with `response_variable`, then `notify.ntfy` at priority 4 when `failed` isn't empty or the action errored); `media/README.md` (the WAV isn't in git; how to make it, §2.4).
- **CI:** start one `mock-airplay` in the workflow, and add the plugin with it to `dev/ci-config`, so the footprint job measures with the plugin running. Discovery is off there.
- **Footprint** (Mac, quiet machine): `cargo xtask size`, `startup` and `idle --duration 10m` on `dev/ci-config`, and one idle run without the `airplay` plugin to show its own cost against §3's 3 MB. `cargo bloat --crates` for `lar_hap`, `lar_airplay` and `lar_plugin_airplay` against D82's 200 KB. If the size grows past the 3 % ratchet, report and stop: the orchestrator decides with Jim.
- **`docs/airplay.md`:** the Home app setting; the config; converting clips (`afconvert`, `ffmpeg`, `say`); the actions with examples; the self-test; `airplay-cli`; troubleshooting (pairing refused, speaker not found → `host:`, busy speaker, stereo pairs not supported); the compatibility table (filled in at L1).
- **Size:** about 400 lines plus measurements.

### L1: First sound (the orchestrator with Jim)

- **Needs:** CL merged, A1 passed, L0 done. **About 30 minutes of Jim's time,** at a time he picks. Jim stands near the speaker and says what he hears. The service keeps running; `plugins/airplay.yaml` isn't installed yet.
- **Steps:**
  1. `airplay-cli discover`: the four HomePods are listed as usable (**A0's exit**).
  2. **Pilot tone:** `airplay-cli tone Kitchen --volume 0.15 --seconds 3 --capture <scratchpad>/l1.capture`. Jim hears a clean 440 Hz tone. **Loud noise instead means the byte order is wrong:** flip `PCM_BIG_ENDIAN`, rebuild, and try again. Silence: read the capture, and stop here if it isn't clear why.
  3. **The clip:** convert it (§2.4) into the scratchpad, then `airplay-cli play Kitchen --file intruder.wav --volume 0.3`. Jim hears the siren. Ctrl-C after 10 s: silent within 2 s (**A2's exit**, with step 4).
  4. **Volume:** play with `--volume 0.15`, then 0.5 through a second command (the plugin path is tested in wave 6). Afterwards Jim checks in the Home app that the Kitchen HomePod's volume is back where it was (D87). If the HomePod restores its own volume, note it; the restore step stays anyway unless it causes a jump Jim dislikes.
  5. **A busy speaker:** Jim plays music on the Kitchen HomePod from his iPhone; then a tone. Record whether Lar takes over, gets 453, or fails, and whether the music comes back afterwards.
  6. **Each other HomePod** once with a tone at 0.15, including Living Room (the first-generation HomePod).
  7. **The drill:** `airplay-cli play <L0's speakers> --file intruder.wav --repeat forever --volume 0.3`; all start within 5 s; Ctrl-C silences all within 3 s (**A3's exit**, through the CLI; wave 6 repeats it through Lar).
  8. While one HomePod plays, `dns-sd -L` shows whether status flag bit 17 is set (for `session_active`).
  9. Fill in the compatibility table in `docs/airplay.md`. Commit a short, anonymised excerpt of the capture as `crates/lar-airplay/tests/fixtures/real_session.txt` (no keys, no `shk`; ids replaced), plus a test that every RTSP response in it parses. Delete the scratch copy and the scratch WAV.
  10. If a HomePod needs something this phase doesn't do (PTP, buffered audio, a different format), stop and write a small card for it.

---

## 12. Launch order

| Step | Start | When |
|---|---|---|
| 0 | Free disk space (§3.3); L0 step 1 (fixtures) | now |
| 1 | F0 (and L0 steps 2–5 with Jim, any time before step 7) | now |
| 2 | SR, HK, PX, RT | F0 merged |
| 3 | AU, DS, PG, PY | as slots free up in step 2 |
| 4 | CN, MK (and ST once AU is in) | SR, HK, RT, PX merged |
| 5 | A1 by the orchestrator (silent) | CN merged |
| 6 | SE | CN, ST, MK merged |
| 7 | CL, then E | SE merged (CL also needs DS, PY) |
| 8 | L1 with Jim | CL merged, A1 passed, L0 done |

At most 4 agents at once. Each brief is §4 + §5 + the card, and starts with `git merge --ff-only main` and the card's own `CARGO_TARGET_DIR`.

---

## 13. Wave 6: Going live (main session with Jim)

Restart the service only between runs: not within 10 minutes of 00:00 (midnight tasks), 06:45 (Wakeup) or 19:30 (Bedtime), and not during a Phase 5 pairing session.

1. **The clip.** `afconvert` `intruder.mp3` into `~/Library/Application Support/Lar/media/intruder.wav` (§2.4).
2. **Upgrade the service.** Build `--release`; **`rm` `~/.local/bin/lar`, then copy** the new binary; `lar service install --config "…/Lar"` (steps in `docs/running-on-macos.md`).
3. **Install the config.** Copy `plugins/airplay.yaml`, the two siren scripts and `airplay_self_test.yaml` into the live config; `lar check`; restart. If Jim said yes in L0 step 5, add the siren step to `leak_alert.yaml` too.
4. **First look.** `lar status` shows `airplay` ok with "4 speakers ready"; `lar states` shows four `media_player`s `idle` with their models; `lar call airplay.self_test` passes on all four.
5. **The siren drill, at the time Jim picked:** `lar call script.homepod_siren` (at Jim's volume for the drill); all chosen HomePods sound within 5 s; `lar call media_player.volume_set` on one of them changes its volume audibly mid-clip; `lar call script.homepod_siren_stop` silences them within 3 s; `lar history media_player.kitchen` shows `playing` and `idle`. The volumes are back afterwards (**A3's exit through Lar**).
6. **Restart drill.** Start the siren at a low volume; restart the service; every HomePod is silent within 3 s; after the restart a tone plays.
7. **Self-test alert drill.** Set one speaker's `host:` to an unused address, `lar run airplay_self_test`, and check that the ntfy push arrives on Jim's phone; put the config back.
8. **Measure** with the real speakers: `cargo xtask idle --duration 10m --config "…/Lar"` (service stopped for the run, scratch port 18124), added to `BASELINE.md` against Phase 5's live number and §3's limits.
9. **Write back to the main plan** (the next revision; Phase 4's and 5's write-backs come first if still open): the new phase numbers (D77) in §6 and the header; §7.2 with what was built, D77–D93 in short and the milestones done; §5.4–5.6 (`lar-hap` exists now; `symphonia` rejected for its license; hand-written plist, mDNS and WAV; `crypto-bigint` reused); §3's numbers; §2 (the HomePods are on Lar); §4.6 (the siren now waits only for the alarm, Phase 9); §10 (risks, with what was learned); §11 (Phase 6 needed no credentials).

**Rolling back:** move `plugins/airplay.yaml` and the scripts out and restart. Nothing on the HomePods changes: transient pairing leaves no trace on them.

---

## 14. Exit checklist

- [ ] Every agent card (F0, SR, HK, PX, RT, AU, DS, PG, PY, CN, ST, MK, SE, CL, E) merged; tests, clippy and `cargo deny check` clean, with no change to `deny.toml`.
- [ ] E's end-to-end test passes locally, and CI is green.
- [ ] A1: silent pairing and encrypted `GET /info` on all four HomePods.
- [ ] L1: clean sound on every HomePod; the clip; volume; the busy-speaker behaviour recorded; the drill through the CLI.
- [ ] Wave 6: the siren drill through Lar passed, the volumes came back, and the restart drill passed.
- [ ] The self-test automation is live, and its forced failure reached Jim's phone.
- [ ] Footprint with the real speakers is in `BASELINE.md` and inside §3's budgets (or the baseline was raised with Jim's OK).
- [ ] `docs/airplay.md` has the compatibility table.
- [ ] The main plan is updated (wave 6 step 9).

---

## 15. What Jim needs to provide

- **For L0:** a look at the Home app setting; which HomePods sound the siren; when sound tests may run; that the intruder clip is the right one; yes or no to the leak siren.
- **For L1:** about 30 minutes near the HomePods: listening to a quiet tone and the siren on each, one music-then-tone check from his iPhone, and the drill.
- **For wave 6:** the siren drill at a time the family expects it, a look at the ntfy push, and approval if the binary grows past the 3 % ratchet.
- **Not needed:** any password, account, PIN or key. Transient pairing needs none.

---

## 16. Risks

| Risk | Mitigation |
|---|---|
| A HomePod software update changes AirPlay or stops transient pairing | The nightly light self-test pushes a warning (D89); the compatibility table records what worked; the critical push stays the alarm's main channel (main plan §10); a small card for PTP or buffered audio if Apple requires it (A4) |
| The SRP details differ from Apple's in an edge case | fast-srp's HAP vectors (SR test 1); D81's one retry; A1 pairs with the real speakers before any sound code is trusted |
| The byte order is wrong, and the first sound is loud noise | L1 step 2 starts with a short tone at volume 0.15; `PCM_BIG_ENDIAN` is one constant |
| A speaker is playing music when the siren starts | Busy retries (D86); L1 step 5 records what really happens before go-live |
| The siren leaves a HomePod at full volume | D87 restores the volume read from `GET /info`; L1 step 4 and wave 6 step 5 check it |
| Discovery fails under the launchd service (Local Network privacy) | Speakers can be given by `host:`; `docs/airplay.md` says so; wave 6 step 4 shows it before the drill |
| Wi-Fi loses packets | Retransmits rebuilt from the clip (D91); the speaker's 1.5 s buffer; reconnects during a repeating play (D86) |
| Lar crashes in the middle of the siren | The HomePods go silent within about 1.5 s (D88); the supervisor restarts the plugin; the alarm (Phase 9) keeps its critical push |
| An agent makes a sound in the house | D93: no agent connects to a real speaker; the only live tests that agents write are `#[ignore]` |
| The first-generation HomePod (Living Room) behaves differently | A1 and L1 step 6 test it on its own |
| A HomePod gets put in a stereo pair later | Out of scope; `docs/airplay.md` warns that pyatv users see failures with pairs |
| The new crates add too much size | D82's 200 KB target; E measures with `cargo bloat`; the ratchet stops it for a decision |
| Parallel agents fill the disk (14 GB free) or the memory | Clean the shared target first; build without debug info; at most 4 agents; delete each target directory after merging; `df -h` before each batch |
| Phase 5's sensor pairing and Phase 6's go-live both restart the service | Wave 6 waits until no pairing session is open; the restart windows still apply |
| Copyright of the intruder clip | It stays out of the repository; only the live config holds the WAV |

---

## 17. Progress log

**2026-11-12:** drafted. Jim asked to plan Project A as Phase 6. Research, all read-only: the five AirPlay devices from `dns-sd` and one plain `GET /info` (§2.1); pyatv's AirPlay 2 path at `b277a4c8222e` (§2.2); fast-srp's HAP vectors at `e3c2c85d8fff`; the crates (§2.3, `symphonia` is MPL-2.0); the siren clip in `~/Downloads` (§2.4). A one-shot mDNS probe (a short Python script with only the standard library) showed that every device answers a legacy unicast query; L0 step 1 does the same to save two raw answers. A test conversion of the clip with `afconvert` showed Apple's `FLLR` padding chunk. No code yet.

**2026-11-12 (implementation, wave 0–2):** Jim: "Implement phase-6-plan.md with subagents", and "Do not run the drill yet ... Only run the drill when I give you the go ahead." Freed 16 GB of build cache. L0 step 1 fixtures committed (all four HomePods and the Apple TV answered the one-shot mDNS query). F0, PX, RT, HK, SR, AU, DS, CN merged. Orchestrator changes: accepted F0's `MockReceiver::start_on` (for `--port`); DS also refuses flag bit 27 (legacy pairing), as pyatv's `get_pairing_requirement` does. A1 passed on all four HomePods (§2.1). L0 steps 2–5 (Jim's answers) still open; no sound played.

**2026-11-12 (implementation, waves 3–5):** PY, PG, MK, ST, SE, CL and E merged; every agent card is in. Review fixes sent back: PG (tone 440 Hz/2 s per D83; D80 refusal), SE (end order FLUSH → restore → TEARDOWN per D88). Accepted CL's contract change (trace-level `lar_airplay::tap` events for `--capture`). Silent checks through the full code: the light self-test passes on all four HomePods; `airplay-cli discover` lists them as usable (Mac and Apple TV refused: PIN flag); `airplay-cli info Kitchen` pairs in 205 ms. Workspace fmt, clippy, tests and `cargo deny` clean. **Open:** release binary +332,944 B (+4.94 %), over D82's 200 KB and the 3 % ratchet: Jim decides (raise baseline or shrink); L0 steps 2–5; L1 and the wave 6 drill wait for Jim's go (no sound played yet). Not pushed.

**2026-11-13 (size, first sound, go-live):** Jim chose to raise the size baseline (macOS 7,071,888 B; Linux x86_64 9,648,904 B from CI run 43525341097). L1 step 2 on Master at volume 0.2 (Jim's go): the first try timed out on the second `SETUP`, because the HomePod waits for an answer to its NTP timing request and Lar only started its timing responder at `play`. Fixed: the responder starts before the first `SETUP`, as pyatv's `TimingServer` does; `mock-airplay` now withholds the stream `SETUP` until a timing answer, so the old code fails the tests. Retry: Jim heard a clean tone (so the big-endian byte order is right). CI green (one macOS `zwave_e2e` flake, passed on rerun). **Wave 6 steps 1–4 done (16:30–16:40 PST):** clip converted to the live `media/intruder.wav` (45.6 s); service upgraded; `airplay.yaml`, both siren scripts and the self-test automation installed; `lar check` ok; `airplay` ok, four `media_player`s idle; `lar call airplay.self_test` passes on all four (pair 114–132 ms) under launchd. **Open:** L0 answers (siren speakers default to all four, clip, leak siren); L1 steps 3–10 and wave 6 steps 5–6 (sound, on Jim's go); step 7 (self-test push drill); step 8 (idle measurement with the real speakers); step 9 (main-plan write-back).

**2026-11-13 (wave 6 step 7, 16:47 PST):** self-test alert drill. Master Bath set to `host: 192.0.2.1:7000` (an address nothing answers), service restarted, `lar run airplay_self_test`: the self-test took 3.5 s, the `if` branch fired and `notify.ntfy` (priority 4) returned ok in 254 ms. Config restored (same as the repo's), service restarted, the self-test passes on all four again. Jim confirmed the push reached his phone (exit checklist: forced failure reached Jim's phone).

**2026-11-13 (the clip, 17:01 PST, Jim's go):** `lar call media_player.play_media` on `media_player.master` with `intruder.wav` at volume 0.3, through the live service: `started` at once, `playing` 17:01:23 → `idle` 17:02:10 (the 45.6 s clip once). First sound through the plugin path. Meanwhile the service restarted four times (16:51–16:59) for Phase 5 sensor pairing (the Z-Wave stick went from 11 to 12 nodes); not an AirPlay fault.

**2026-11-13 (L0 step 3 answered):** Jim, after hearing the clip on Master: "Looks good. For intruder alerts, use all 4 homepods." The siren scripts already name all four (repo and live config); no change needed. The clip is accepted. Still open from L0: the leak siren (step 5).

**2026-11-14 (L0 step 5 answered, in Phase 7 planning):** Jim: "No siren for leaks, the flood sensors should not be part of the security system." No change to `leak_alert.yaml`.
