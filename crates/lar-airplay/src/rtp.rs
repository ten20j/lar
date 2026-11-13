//! RTP audio, sync, timing and retransmit packets (pyatv `protocols/raop/packets.py` and
//! `timing.py`). Card RT writes the bodies.

use std::time::Duration;

/// NTP time, 32.32 fixed point since 1900.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NtpTime(pub u64);

impl NtpTime {
    /// From a time since the Unix epoch: adds 0x83AA7E80 seconds.
    pub fn from_unix(since_epoch: Duration) -> Self {
        let _ = since_epoch;
        todo!("card RT")
    }

    /// The whole seconds.
    pub fn secs(self) -> u32 {
        todo!("card RT")
    }

    /// The fraction, in 1/2^32 s.
    pub fn frac(self) -> u32 {
        todo!("card RT")
    }

    /// This time plus `frames` at `rate` frames per second.
    pub fn add_frames(self, frames: u64, rate: u32) -> Self {
        let _ = (frames, rate);
        todo!("card RT")
    }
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
        todo!("card RT")
    }

    /// Reads a header from the start of `b`.
    pub fn decode(b: &[u8]) -> Result<Self, RtpError> {
        let _ = b;
        todo!("card RT")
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
        todo!("card RT")
    }

    /// Reads a packet.
    pub fn decode(b: &[u8]) -> Result<Self, RtpError> {
        let _ = b;
        todo!("card RT")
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
        todo!("card RT")
    }

    /// Reads a packet.
    pub fn decode(b: &[u8]) -> Result<Self, RtpError> {
        let _ = b;
        todo!("card RT")
    }
}

/// pyatv TimingServer.datagram_received: reply, seq 7, reference = the request's send time, received = sent = now.
pub fn timing_reply(request: &TimingPacket, now: NtpTime) -> TimingPacket {
    let _ = (request, now);
    todo!("card RT")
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
        todo!("card RT")
    }

    /// Reads a request.
    pub fn decode(b: &[u8]) -> Result<Self, RtpError> {
        let _ = b;
        todo!("card RT")
    }
}

/// 0x80 0xD6, the original sequence number, then the original packet.
pub fn retransmit_reply(original: &[u8]) -> Vec<u8> {
    let _ = original;
    todo!("card RT")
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
    let _ = packet;
    todo!("card RT")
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
