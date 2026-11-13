//! Tests for the RTP packet codecs.

use std::time::Duration;

use lar_airplay::rtp::{
    AudioHeader, Kind, NtpTime, RetransmitRequest, RtpError, SyncPacket, TimingPacket, kind,
    retransmit_reply, timing_reply,
};

#[test]
fn audio_header_bytes() {
    let h = AudioHeader {
        first: true,
        seq: 0x0102,
        timestamp: 66_150,
        ssrc: 0xAABB_CCDD,
    };
    assert_eq!(
        h.encode(),
        [
            0x80, 0xE0, 0x01, 0x02, 0x00, 0x01, 0x02, 0x66, 0xAA, 0xBB, 0xCC, 0xDD
        ]
    );
    assert_eq!(AudioHeader::decode(&h.encode()), Ok(h));
    let h2 = AudioHeader { first: false, ..h };
    assert_eq!(h2.encode()[1], 0x60);
    assert_eq!(AudioHeader::decode(&h2.encode()), Ok(h2));
}

#[test]
fn sync_packet_bytes() {
    let p = SyncPacket {
        first: true,
        rtp_minus_latency: 0x1111_2222,
        ntp: NtpTime(0x3333_4444_5555_6666),
        rtp_now: 0x7777_8888,
    };
    let b = p.encode();
    assert_eq!(&b[..4], &[0x90, 0xD4, 0x00, 0x07]);
    assert_eq!(&b[4..8], &[0x11, 0x11, 0x22, 0x22]);
    assert_eq!(&b[8..16], &[0x33, 0x33, 0x44, 0x44, 0x55, 0x55, 0x66, 0x66]);
    assert_eq!(&b[16..], &[0x77, 0x77, 0x88, 0x88]);
    assert_eq!(SyncPacket::decode(&b), Ok(p));
    let q = SyncPacket { first: false, ..p };
    assert_eq!(&q.encode()[..4], &[0x80, 0xD4, 0x00, 0x07]);
    assert_eq!(SyncPacket::decode(&q.encode()), Ok(q));
}

#[test]
fn timing_request_decodes_and_reply_is_built() {
    let mut raw = vec![0x80, 0xD2, 0x00, 0x07, 0, 0, 0, 0];
    raw.extend_from_slice(&1u64.to_be_bytes());
    raw.extend_from_slice(&2u64.to_be_bytes());
    raw.extend_from_slice(&3u64.to_be_bytes());
    let req = TimingPacket::decode(&raw).unwrap();
    assert!(!req.reply);
    assert_eq!(req.seq, 7);
    assert_eq!(req.sent, NtpTime(3));
    assert_eq!(kind(&raw), Kind::Timing);

    let now = NtpTime(0xAAAA_BBBB_CCCC_DDDD);
    let rep = timing_reply(&req, now);
    assert!(rep.reply);
    assert_eq!(rep.seq, 7);
    assert_eq!(rep.reference, NtpTime(3));
    assert_eq!((rep.received, rep.sent), (now, now));
    let b = rep.encode();
    assert_eq!(&b[..4], &[0x80, 0xD3, 0x00, 0x07]);
    assert_eq!(&b[4..8], &[0; 4]);
    assert_eq!(TimingPacket::decode(&b), Ok(rep));
    assert_eq!(kind(&b), Kind::TimingReply);
    // A request round-trips too.
    assert_eq!(TimingPacket::decode(&req.encode()), Ok(req));
}

#[test]
fn retransmit_request_and_reply() {
    let r = RetransmitRequest::decode(&[0x80, 0xD5, 0x00, 0x01, 0x12, 0x34, 0x00, 0x03]).unwrap();
    assert_eq!(
        r,
        RetransmitRequest {
            first_seq: 0x1234,
            count: 3
        }
    );
    assert_eq!(r.encode(), [0x80, 0xD5, 0x00, 0x01, 0x12, 0x34, 0x00, 0x03]);

    let mut original = vec![0x80, 0x60, 0x12, 0x34];
    original.extend(4u8..20);
    let reply = retransmit_reply(&original);
    assert_eq!(&reply[..4], &[0x80, 0xD6, 0x12, 0x34]);
    assert_eq!(&reply[4..], &original[..]);
    assert_eq!(kind(&reply), Kind::RetransmitReply);
}

#[test]
fn ntp_time() {
    let t = NtpTime::from_unix(Duration::from_millis(1500));
    assert_eq!(t.secs(), 0x83AA_7E81);
    assert_eq!(t.frac(), 0x8000_0000);
    let u = t.add_frames(44_100, 44_100);
    assert_eq!(u.0, t.0 + (1u64 << 32));
    assert_eq!(t.add_frames(22_050, 44_100).frac(), 0);
    // Wrapping instead of panicking, and a zero rate is harmless.
    let _ = NtpTime(u64::MAX).add_frames(u64::MAX, 1);
    assert_eq!(t.add_frames(5, 0), t);
}

#[test]
fn kinds_with_and_without_marker() {
    for (byte, want) in [
        (0x52, Kind::Timing),
        (0x53, Kind::TimingReply),
        (0x54, Kind::Sync),
        (0x55, Kind::RetransmitRequest),
        (0x56, Kind::RetransmitReply),
        (0x60, Kind::Audio),
        (0x41, Kind::Unknown(0x41)),
    ] {
        assert_eq!(kind(&[0x80, byte]), want);
        assert_eq!(kind(&[0x80, byte | 0x80]), want);
    }
    assert_eq!(kind(&[]), Kind::Unknown(0));
    assert_eq!(kind(&[0x80]), Kind::Unknown(0));
}

#[test]
fn decoders_reject_short_and_wrong_type_input() {
    let audio = AudioHeader {
        first: false,
        seq: 1,
        timestamp: 2,
        ssrc: 3,
    }
    .encode();
    let sync = SyncPacket {
        first: false,
        rtp_minus_latency: 1,
        ntp: NtpTime(2),
        rtp_now: 3,
    }
    .encode();
    let timing = TimingPacket {
        reply: false,
        seq: 7,
        reference: NtpTime(0),
        received: NtpTime(0),
        sent: NtpTime(1),
    }
    .encode();
    let rexmit = RetransmitRequest {
        first_seq: 1,
        count: 1,
    }
    .encode();
    assert_eq!(AudioHeader::decode(&audio[..11]), Err(RtpError::Short));
    assert_eq!(SyncPacket::decode(&sync[..19]), Err(RtpError::Short));
    assert_eq!(TimingPacket::decode(&timing[..31]), Err(RtpError::Short));
    assert_eq!(
        RetransmitRequest::decode(&rexmit[..7]),
        Err(RtpError::Short)
    );
    assert_eq!(AudioHeader::decode(&[]), Err(RtpError::Short));
    // Wrong type byte.
    assert_eq!(AudioHeader::decode(&sync[..12]), Err(RtpError::Type(0xD4)));
    assert_eq!(SyncPacket::decode(&timing[..20]), Err(RtpError::Type(0xD2)));
    assert_eq!(
        TimingPacket::decode(&sync.repeat(2)[..32]),
        Err(RtpError::Type(0xD4))
    );
    assert_eq!(
        RetransmitRequest::decode(&audio[..8]),
        Err(RtpError::Type(0x60))
    );
}
