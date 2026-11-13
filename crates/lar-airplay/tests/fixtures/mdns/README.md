# Raw mDNS answers from real HomePods

Captured 2026-11-12 (L0 step 1 of phase-6-plan.md): one PTR query for
`_airplay._tcp.local` sent from an ordinary UDP port to 224.0.0.251:5353; each
file is the first unicast reply from one speaker ("legacy unicast", RFC 6762
§6.7). All four HomePods and the Apple TV answered within 2 s.

The private TXT values (`deviceid`, `btaddr`, `gid`, `pi`, `psi`, `pk`) were
replaced by fake values of the same length, and every AAAA record's address by
one in 2001:db8::/32, so each packet stays a valid DNS message. The A record is
the real LAN address.

Both replies: header id 0, flags 0x8400 (response, authoritative), 1 question,
1 answer, 0 authority. Every record has class 1 (no cache-flush bit) and TTL 10.
Answer: the PTR. Additional: SRV, the `_airplay` TXT (443 bytes), a
`_device-info._tcp` TXT, the AAAA records, then the A record. Names use DNS
compression pointers.

| | `kitchen.bin` | `living_room.bin` |
|---|---|---|
| Size | 688 bytes | 673 bytes |
| Additional records | 7 (3 AAAA) | 6 (2 AAAA) |
| Instance name | `Kitchen._airplay._tcp.local` | `Living Room._airplay._tcp.local` (with a space) |
| SRV target, port | `Kitchen.local`, 7000 | `Living-Room.local`, 7000 |
| A | 192.168.68.79 | 192.168.68.68 |
| `model` | `AudioAccessory5,1` (HomePod mini) | `AudioAccessory1,1` (HomePod, 1st gen) |
| `features` | `0x4A7FCA00,0x3C356BD0` | `0x4A7FCA00,0x3C356BD0` |
| `flags` | `0x80404` | `0x80404` |
| `acl` | `0` | `0` |
| `srcvers` / `osvers` | `1005.13.2` / `27.2` | `1005.13.2` / `27.2` |
| `deviceid` (fake) | `02:8f:d4:29:7E:c3` | `02:8F:D4:29:7E:C3` |

`features` as one 64-bit number is 0x3C356BD04A7FCA00 (the second word is the
high half): bits 9, 38, 40, 41, 43, 46 and 48 are set, so the speaker supports
AirPlay 2 and transient pairing (D80).
