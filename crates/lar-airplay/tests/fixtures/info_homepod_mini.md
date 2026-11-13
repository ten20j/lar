# `info_homepod_mini.bplist`

The Kitchen HomePod mini's answer to a plain, unpaired `GET /info` on port 7000
(captured 2026-11-12, L0 step 1 of phase-6-plan.md). 1,994 bytes, written by
Apple's own encoder (`plutil -convert binary1`).

`deviceID`, `macAddress`, `pi`, `psi`, `senderAddress`, `pk` and the private
values inside `txtAirPlay` (`deviceid`, `btaddr`, `gid`, `pi`, `psi`, `pk`)
were replaced by fake values of the same length. Everything else is as the
speaker sent it.

Fields PX's test checks:

| Key | Type | Value |
|---|---|---|
| `model` | string | `AudioAccessory5,1` |
| `name` | string | `Kitchen` |
| `sourceVersion` | string | `1005.13.2` |
| `osBuildVersion` | string | `24K122` |
| `protocolVersion` | string | `1.1` |
| `deviceID` | string (fake) | `02:8f:d4:29:7E:c3` |
| `initialVolume` | real (f64) | `-10.034331321716309` |
| `statusFlags` | integer | `525316` (0x80404) |
| `features` | integer | `4338492358388599296` (0x3C356BD04A7FCA00) |
| `volumeControlType` | integer | `3` |
| `vv` | integer | `1` |
| `pk` | data (fake) | 32 bytes, 0x01..0x20 |
| `txtAirPlay` | data | 443 bytes (a DNS TXT record body) |
| `supportedFormats` | dict | `audioStream` = `21235712` (0x1440800, includes PCM 0x800) |
| `supportedFormats.bufferStream` | integer | `-577021992844656640` (negative: a 64-bit value with the top bit set) |
| `supportedAudioFormatsExtended.bufferStream` | array | 34 integers, the first `71` |
| `forwardFrameUserData` | bool | `false` |
| `hasUDPMirroringSupport` | bool | `true` |
| `playbackCapabilities` | dict | 10 bools |
