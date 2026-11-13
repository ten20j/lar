//! RTP audio, sync, timing and retransmit packets (pyatv `protocols/raop/packets.py` and
//! `timing.py`). All fields are big-endian.

use std::time::Duration;

/// Seconds from 1900-01-01 (the NTP epoch) to 1970-01-01 (the Unix epoch).
const NTP_UNIX_OFFSET: u64 = 0x83AA_7E80;

// Packet type bytes (byte 1 without the marker bit).
const T_TIMING: u8 = 0x52;
const T_TIMING_REPLY: u8 = 0x53;
const T_SYNC: u8 = 0x54;
const T_RETRANSMIT_REQUEST: u8 = 0x55;
const T_RETRANSMIT_REPLY: u8 = 0x56;
const T_AUDIO: u8 = 0x60;

/// NTP time, 32.32 fixed point since 1900.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NtpTime(pub u64);

impl NtpTime {
    /// From a time since the Unix epoch: adds 0x83AA7E80 seconds.
    pub fn from_unix(since_epoch: Duration) -> Self {
        let secs = since_epoch.as_secs().wrapping_add(NTP_UNIX_OFFSET) & 0xFFFF_FFFF;
        // nanos < 1e9, so the product fits in u64 and the quotient is below 2^32.
        let frac = (u64::from(since_epoch.subsec_nanos()) << 32) / 1_000_000_000;
        NtpTime((secs << 32) | frac)
    }

    /// The whole seconds.
    pub fn secs(self) -> u32 {
        (self.0 >> 32) as u32
    }

    /// The fraction, in 1/2^32 s.
    pub fn frac(self) -> u32 {
        self.0 as u32
    }

    /// This time plus `frames` at `rate` frames per second.
    pub fn add_frames(self, frames: u64, rate: u32) -> Self {
        if rate == 0 {
            return self;
        }
        let add = (u128::from(frames) << 32) / u128::from(rate);
        NtpTime(self.0.wrapping_add(add as u64))
    }
}

/// Checks the length and the type byte (ignoring the marker bit).
fn check(b: &[u8], len: usize, want: u8) -> Result<(), RtpError> {
    if b.len() < len {
        return Err(RtpError::Short);
    }
    if b[1] & 0x7F != want {
        return Err(RtpError::Type(b[1]));
    }
    Ok(())
}

fn be16(b: &[u8], at: usize) -> u16 {
    u16::from_be_bytes([b[at], b[at + 1]])
}

fn be32(b: &[u8], at: usize) -> u32 {
    u32::from_be_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

fn be64(b: &[u8], at: usize) -> u64 {
    (u64::from(be32(b, at)) << 32) | u64::from(be32(b, at + 4))
}

/// The 12-byte header of an audio packet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AudioHeader {
    /// True for the first packet of a stream (marker bit).
    pub first: bool,
    /// Sequence number.
    pub seq: u16,
    /// RTP timestamp.
    pub timestamp: u32,
    /// Stream id.
    pub ssrc: u32,
}

impl AudioHeader {
    /// The wire form.
    pub fn encode(&self) -> [u8; 12] {
        let mut b = [0u8; 12];
        b[0] = 0x80;
        b[1] = T_AUDIO | if self.first { 0x80 } else { 0 };
        b[2..4].copy_from_slice(&self.seq.to_be_bytes());
        b[4..8].copy_from_slice(&self.timestamp.to_be_bytes());
        b[8..12].copy_from_slice(&self.ssrc.to_be_bytes());
        b
    }

    /// Reads a header from the start of `b`.
    pub fn decode(b: &[u8]) -> Result<Self, RtpError> {
        check(b, 12, T_AUDIO)?;
        Ok(Self {
            first: b[1] & 0x80 != 0,
            seq: be16(b, 2),
            timestamp: be32(b, 4),
            ssrc: be32(b, 8),
        })
    }
}

/// A sync packet on the control port.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SyncPacket {
    /// True for the first sync of a stream (extension bit, 0x90).
    pub first: bool,
    /// The RTP time now, less the latency.
    pub rtp_minus_latency: u32,
    /// The wall-clock time of `rtp_now`.
    pub ntp: NtpTime,
    /// The RTP time of the next packet.
    pub rtp_now: u32,
}

impl SyncPacket {
    /// The wire form.
    pub fn encode(&self) -> [u8; 20] {
        let mut b = [0u8; 20];
        b[0] = if self.first { 0x90 } else { 0x80 };
        b[1] = 0x80 | T_SYNC;
        b[2..4].copy_from_slice(&7u16.to_be_bytes());
        b[4..8].copy_from_slice(&self.rtp_minus_latency.to_be_bytes());
        b[8..16].copy_from_slice(&self.ntp.0.to_be_bytes());
        b[16..20].copy_from_slice(&self.rtp_now.to_be_bytes());
        b
    }

    /// Reads a packet.
    pub fn decode(b: &[u8]) -> Result<Self, RtpError> {
        check(b, 20, T_SYNC)?;
        Ok(Self {
            first: b[0] & 0x10 != 0,
            rtp_minus_latency: be32(b, 4),
            ntp: NtpTime(be64(b, 8)),
            rtp_now: be32(b, 16),
        })
    }
}

/// A timing request or reply on the timing port.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TimingPacket {
    /// True for a reply.
    pub reply: bool,
    /// Sequence number.
    pub seq: u16,
    /// The sender's time when it sent the request.
    pub reference: NtpTime,
    /// When the request arrived.
    pub received: NtpTime,
    /// When the reply left.
    pub sent: NtpTime,
}

impl TimingPacket {
    /// The wire form.
    pub fn encode(&self) -> [u8; 32] {
        let mut b = [0u8; 32];
        b[0] = 0x80;
        b[1] = 0x80 | if self.reply { T_TIMING_REPLY } else { T_TIMING };
        b[2..4].copy_from_slice(&self.seq.to_be_bytes());
        // Bytes 4..8 stay zero.
        b[8..16].copy_from_slice(&self.reference.0.to_be_bytes());
        b[16..24].copy_from_slice(&self.received.0.to_be_bytes());
        b[24..32].copy_from_slice(&self.sent.0.to_be_bytes());
        b
    }

    /// Reads a packet.
    pub fn decode(b: &[u8]) -> Result<Self, RtpError> {
        if b.len() < 32 {
            return Err(RtpError::Short);
        }
        let reply = match b[1] & 0x7F {
            T_TIMING => false,
            T_TIMING_REPLY => true,
            _ => return Err(RtpError::Type(b[1])),
        };
        Ok(Self {
            reply,
            seq: be16(b, 2),
            reference: NtpTime(be64(b, 8)),
            received: NtpTime(be64(b, 16)),
            sent: NtpTime(be64(b, 24)),
        })
    }
}

/// pyatv TimingServer.datagram_received: reply, seq 7, reference = the request's send time, received = sent = now.
pub fn timing_reply(request: &TimingPacket, now: NtpTime) -> TimingPacket {
    TimingPacket {
        reply: true,
        seq: 7,
        reference: request.sent,
        received: now,
        sent: now,
    }
}

/// A request to send packets again.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RetransmitRequest {
    /// The first sequence number wanted.
    pub first_seq: u16,
    /// How many packets from there.
    pub count: u16,
}

impl RetransmitRequest {
    /// The wire form.
    pub fn encode(&self) -> [u8; 8] {
        let mut b = [0u8; 8];
        b[0] = 0x80;
        b[1] = 0x80 | T_RETRANSMIT_REQUEST;
        b[2..4].copy_from_slice(&1u16.to_be_bytes());
        b[4..6].copy_from_slice(&self.first_seq.to_be_bytes());
        b[6..8].copy_from_slice(&self.count.to_be_bytes());
        b
    }

    /// Reads a request.
    pub fn decode(b: &[u8]) -> Result<Self, RtpError> {
        check(b, 8, T_RETRANSMIT_REQUEST)?;
        Ok(Self {
            first_seq: be16(b, 4),
            count: be16(b, 6),
        })
    }
}

/// 0x80 0xD6, the original sequence number, then the original packet.
pub fn retransmit_reply(original: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(original.len() + 4);
    out.push(0x80);
    out.push(0x80 | T_RETRANSMIT_REPLY);
    // The sequence number is at bytes 2-3 of an audio packet; a stub packet gets 0.
    match original.get(2..4) {
        Some(seq) => out.extend_from_slice(seq),
        None => out.extend_from_slice(&[0, 0]),
    }
    out.extend_from_slice(original);
    out
}

/// What a datagram is, by its type byte.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// A timing request.
    Timing,
    /// A timing reply.
    TimingReply,
    /// A sync packet.
    Sync,
    /// A retransmit request.
    RetransmitRequest,
    /// A retransmit reply.
    RetransmitReply,
    /// An audio packet.
    Audio,
    /// Anything else.
    Unknown(u8),
}

/// The kind of a packet, from byte 1 without the marker bit.
pub fn kind(packet: &[u8]) -> Kind {
    let Some(&b1) = packet.get(1) else {
        return Kind::Unknown(0);
    };
    match b1 & 0x7F {
        T_TIMING => Kind::Timing,
        T_TIMING_REPLY => Kind::TimingReply,
        T_SYNC => Kind::Sync,
        T_RETRANSMIT_REQUEST => Kind::RetransmitRequest,
        T_RETRANSMIT_REPLY => Kind::RetransmitReply,
        T_AUDIO => Kind::Audio,
        other => Kind::Unknown(other),
    }
}

/// Why a packet could not be read.
#[derive(Clone, Debug, thiserror::Error, PartialEq)]
pub enum RtpError {
    /// Fewer bytes than the packet needs.
    #[error("packet too short")]
    Short,
    /// The type byte is not the expected one.
    #[error("unexpected packet type {0:#04x}")]
    Type(u8),
}
