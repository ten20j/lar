//! Card ST: the streaming core, with no I/O and no clock.

use std::time::Duration;

use lar_airplay::Repeat;
use lar_airplay::audio::{Clip, Packetizer};
use lar_airplay::rtp::{AudioHeader, NtpTime, RetransmitRequest, SyncPacket, TimingPacket};
use lar_airplay::stream::{StreamParams, Streamer, timing_reply};
use lar_hap::Key32;
use lar_hap::cipher::{nonce, open};

const KEY: [u8; 32] = [0x42; 32];
const SSRC: u32 = 0xCAFE_F00D;

fn wav(samples: &[i16]) -> Vec<u8> {
    let mut data = Vec::new();
    for s in samples {
        data.extend_from_slice(&s.to_le_bytes());
    }
    let mut fmt = Vec::new();
    fmt.extend_from_slice(&1u16.to_le_bytes());
    fmt.extend_from_slice(&1u16.to_le_bytes());
    fmt.extend_from_slice(&44_100u32.to_le_bytes());
    fmt.extend_from_slice(&88_200u32.to_le_bytes());
    fmt.extend_from_slice(&2u16.to_le_bytes());
    fmt.extend_from_slice(&16u16.to_le_bytes());
    let mut body = b"WAVEfmt ".to_vec();
    body.extend_from_slice(&(fmt.len() as u32).to_le_bytes());
    body.extend_from_slice(&fmt);
    body.extend_from_slice(b"data");
    body.extend_from_slice(&(data.len() as u32).to_le_bytes());
    body.extend_from_slice(&data);
    let mut out = b"RIFF".to_vec();
    out.extend_from_slice(&(body.len() as u32).to_le_bytes());
    out.extend_from_slice(&body);
    out
}

fn clip(frames: usize) -> Clip {
    let samples: Vec<i16> = (0..frames).map(|i| (i % 30_000) as i16 + 1).collect();
    Clip::from_wav(&wav(&samples)).expect("valid wav")
}

fn params(first_seq: u16) -> StreamParams {
    StreamParams {
        ssrc: SSRC,
        first_seq,
        audio_key: Key32::from_bytes(KEY),
        start_ntp: NtpTime(0x1234_0000_0000_0000),
    }
}

fn streamer(first_seq: u16, frames: usize, repeat: Repeat) -> Streamer {
    Streamer::new(params(first_seq), Packetizer::new(clip(frames), repeat))
}

/// Opens a packet: returns the header, the tail counter and the plain payload.
fn decrypt(packet: &[u8]) -> (AudioHeader, u64, Vec<u8>) {
    assert_eq!(packet.len(), 12 + 1408 + 16 + 8);
    let header = AudioHeader::decode(packet).expect("header");
    let counter = u64::from_le_bytes(packet[packet.len() - 8..].try_into().expect("8 bytes"));
    let plain = open(
        &Key32::from_bytes(KEY),
        nonce(counter),
        &packet[4..12],
        &packet[12..packet.len() - 8],
    )
    .expect("decrypts");
    (header, counter, plain)
}

/// Collects every packet due by `elapsed`, calling `due` until it gives nothing more.
fn drain(s: &mut Streamer, elapsed: Duration) -> Vec<Vec<u8>> {
    let mut all = Vec::new();
    loop {
        let got = s.due(elapsed);
        if got.is_empty() {
            return all;
        }
        all.extend(got);
    }
}

#[test]
fn first_packet() {
    let mut s = streamer(1234, 100_000, Repeat::Once);
    let pkts = s.due(Duration::ZERO);
    assert_eq!(pkts.len(), 1);
    assert_eq!(pkts[0][0], 0x80);
    assert_eq!(pkts[0][1], 0xE0);
    let (h, _, _) = decrypt(&pkts[0]);
    assert_eq!(h.seq, 1234);
    assert_eq!(h.timestamp, 66_150);
    assert_eq!(h.ssrc, SSRC);
    assert!(h.first);
    // The packets after the first carry 0x60.
    let more = drain(&mut s, Duration::from_secs(1));
    assert_eq!(more[0][1], 0x60);
}

#[test]
fn burst_is_capped_and_catches_up() {
    let mut s = streamer(0, 100_000, Repeat::Once);
    let first = s.due(Duration::from_secs(1));
    assert_eq!(first.len(), 32);
    let mut total = first.len();
    loop {
        let got = s.due(Duration::from_secs(1));
        if got.is_empty() {
            break;
        }
        assert!(got.len() <= 32);
        total += got.len();
    }
    // Packet 125 is due at 0.9977 s, packet 126 at 1.0057 s.
    assert_eq!(total, 126);
    assert_eq!(s.packets_sent(), 126);
    assert_eq!(s.next_seq(), 126);
    assert_eq!(
        s.next_due(),
        Some(Duration::from_nanos(126 * 352 * 1_000_000_000 / 44_100))
    );
}

#[test]
fn packets_decrypt_to_the_payload_with_rising_counters() {
    let packetizer = Packetizer::new(clip(100_000), Repeat::Once);
    let mut s = streamer(0, 100_000, Repeat::Once);
    let pkts = drain(&mut s, Duration::from_secs(1));
    for (n, p) in pkts.iter().enumerate() {
        let (h, counter, plain) = decrypt(p);
        assert_eq!(counter, n as u64, "tail counter");
        assert_eq!(h.seq, n as u16);
        assert_eq!(h.timestamp, 66_150 + 352 * n as u32);
        let want = packetizer.payload(n as u64).expect("in the clip");
        assert_eq!(plain, want.to_vec(), "payload {n}");
    }
}

#[test]
fn sequence_numbers_wrap() {
    let mut s = streamer(65_534, 100_000, Repeat::Once);
    let pkts = drain(&mut s, Duration::from_millis(50));
    let seqs: Vec<u16> = pkts.iter().map(|p| decrypt(p).0.seq).collect();
    assert_eq!(&seqs[..4], &[65_534, 65_535, 0, 1]);
    assert_eq!(s.next_seq(), seqs.len() as u16 - 2);
}

#[test]
fn clip_then_silence_then_finished() {
    let mut s = streamer(0, 1000, Repeat::Once);
    let pkts = drain(&mut s, Duration::from_secs(60));
    // 1,000 frames is 3 packets (the last padded); 66,150 / 352 rounds up to 188.
    assert_eq!(pkts.len(), 3 + 188);
    assert!(s.finished());
    assert_eq!(s.next_due(), None);
    assert!(s.due(Duration::from_secs(3600)).is_empty());
    for (n, p) in pkts.iter().enumerate() {
        let (_, _, plain) = decrypt(p);
        if n < 3 {
            assert!(plain.iter().any(|&b| b != 0), "audio packet {n}");
        } else {
            assert!(plain.iter().all(|&b| b == 0), "silence packet {n}");
        }
    }
    // The last audio packet is zero-padded after frame 999.
    let (_, _, last) = decrypt(&pkts[2]);
    assert!(last[(1000 - 704) * 4..].iter().all(|&b| b == 0));
}

#[test]
fn forever_never_finishes() {
    let mut s = streamer(0, 1000, Repeat::Forever);
    for _ in 0..10 {
        assert_eq!(s.due(Duration::from_secs(3600)).len(), 32);
        assert!(!s.finished());
        assert!(s.next_due().is_some());
    }
}

#[test]
fn sync_packets() {
    let mut s = streamer(0, 1000, Repeat::Forever);
    let a = s.sync();
    assert_eq!(a[0], 0x90);
    let sa = SyncPacket::decode(&a).expect("sync");
    assert_eq!(sa.rtp_now, 66_150);
    assert_eq!(sa.rtp_minus_latency, 0);
    assert_eq!(sa.ntp, NtpTime(0x1234_0000_0000_0000));
    let b = s.sync();
    assert_eq!(b[0], 0x80);
    assert_eq!(b[1], 0xD4);

    // 11,025 packets are 3,880,800 frames: exactly 88 s.
    // Packet 11,024 is due at 11,024 x 352 / 44,100 s (the same integer sum as the core).
    let at = Duration::from_nanos(11_024 * 352 * 1_000_000_000 / 44_100);
    drain(&mut s, at);
    assert_eq!(s.packets_sent(), 11_025);
    let c = SyncPacket::decode(&s.sync()).expect("sync");
    assert!(!c.first);
    assert_eq!(c.rtp_now, s.rtp_time());
    assert_eq!(c.rtp_now, 66_150 + 11_025 * 352);
    assert_eq!(c.rtp_minus_latency, c.rtp_now - 66_150);
    assert_eq!(c.ntp, NtpTime(0x1234_0000_0000_0000 + (88u64 << 32)));
    // And the helper agrees that 44,100 frames are exactly 1 s.
    assert_eq!(NtpTime(0).add_frames(44_100, 44_100), NtpTime(1 << 32));
}

#[test]
fn retransmit_rebuilds_packets_with_new_counters() {
    let mut s = streamer(65_000, 200_000, Repeat::Once);
    let sent = drain(&mut s, Duration::from_millis(400));
    assert!(sent.len() > 40);
    let n = sent.len();
    let req = RetransmitRequest {
        first_seq: 65_000 + 10,
        count: 3,
    }
    .encode();
    let replies = s.on_control(&req);
    assert_eq!(replies.len(), 3);
    for (k, r) in replies.iter().enumerate() {
        assert_eq!(&r[..2], &[0x80, 0xD6]);
        assert_eq!(u16::from_be_bytes([r[2], r[3]]), 65_000 + 10 + k as u16);
        let orig = &sent[10 + k];
        let rebuilt = &r[4..];
        assert_eq!(&rebuilt[..12], &orig[..12], "same header");
        let (_, c_old, p_old) = decrypt(orig);
        let (_, c_new, p_new) = decrypt(rebuilt);
        assert_eq!(p_old, p_new);
        assert_eq!(c_new, n as u64 + k as u64, "a new counter each time");
        assert_ne!(c_old, c_new);
    }
    // Nothing is queued for sending: the packet count does not move.
    assert_eq!(s.packets_sent(), n as u64);
}

#[test]
fn retransmit_refuses_old_future_and_junk() {
    let mut s = streamer(0, 2_000_000, Repeat::Once);
    drain(&mut s, Duration::from_secs(20));
    assert!(s.packets_sent() > 1_100);
    let next = s.next_seq();
    let ask = |first: u16, count: u16| {
        RetransmitRequest {
            first_seq: first,
            count,
        }
        .encode()
    };
    // 1,025 packets back is too old; 1,024 back is the oldest allowed.
    assert!(s.on_control(&ask(next.wrapping_sub(1025), 1)).is_empty());
    assert_eq!(s.on_control(&ask(next.wrapping_sub(1024), 1)).len(), 1);
    // The next packet has not been sent yet.
    assert!(s.on_control(&ask(next, 1)).is_empty());
    // A huge count is bounded by the window.
    assert!(s.on_control(&ask(next.wrapping_sub(5), 65_535)).len() <= 5);
    // Junk.
    assert!(s.on_control(&[]).is_empty());
    assert!(s.on_control(&[0x80]).is_empty());
    assert!(s.on_control(&[0x55; 5]).is_empty());
    assert!(s.on_control(&[0x80, 0xD4, 0, 7, 1, 2, 3, 4]).is_empty());
    assert!(s.on_control(&[0xFF; 100]).is_empty());
}

#[test]
fn retransmit_before_the_stream_began_gets_no_reply() {
    let mut s = streamer(100, 100_000, Repeat::Once);
    s.due(Duration::ZERO);
    let req = RetransmitRequest {
        first_seq: 90,
        count: 5,
    }
    .encode();
    assert!(s.on_control(&req).is_empty());
}

#[test]
fn timing_replies() {
    let request = TimingPacket {
        reply: false,
        seq: 7,
        reference: NtpTime(1),
        received: NtpTime(2),
        sent: NtpTime(0xAABB_CCDD_1122_3344),
    };
    let now = NtpTime(0x0102_0304_0506_0708);
    let got = timing_reply(&request.encode(), now).expect("reply");
    let mut want = [0u8; 32];
    want[0] = 0x80;
    want[1] = 0xD3;
    want[3] = 7;
    want[8..16].copy_from_slice(&0xAABB_CCDD_1122_3344u64.to_be_bytes());
    want[16..24].copy_from_slice(&now.0.to_be_bytes());
    want[24..32].copy_from_slice(&now.0.to_be_bytes());
    assert_eq!(got, want);
    // A reply, a sync packet, a short datagram and noise are not requests.
    assert_eq!(timing_reply(&got, now), None);
    assert_eq!(timing_reply(&[0x80, 0xD4, 0, 7], now), None);
    assert_eq!(timing_reply(&[], now), None);
    assert_eq!(timing_reply(&[0x80, 0xD2, 1, 2, 3], now), None);
}

#[test]
fn a_sample_goes_out_big_endian() {
    let mut s = Streamer::new(
        params(0),
        Packetizer::new(
            Clip::from_wav(&wav(&[0x1234; 400])).expect("wav"),
            Repeat::Once,
        ),
    );
    let pkts = s.due(Duration::ZERO);
    let (_, _, plain) = decrypt(&pkts[0]);
    // Mono plays on both channels.
    assert_eq!(&plain[..4], &[0x12, 0x34, 0x12, 0x34]);
}

#[test]
fn debug_hides_the_key() {
    let p = params(0);
    assert!(format!("{p:?}").contains("<secret>"));
    let s = streamer(0, 1000, Repeat::Once);
    assert!(!format!("{s:?}").contains("Key32"));
}
