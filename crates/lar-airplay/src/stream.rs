//! The streaming core, with no I/O: it decides which RTP packets are due and answers control
//! datagrams. Card ST writes the bodies.

use std::fmt;
use std::time::Duration;

use lar_hap::Key32;
use lar_hap::cipher::CounterCipher;

use crate::audio::Packetizer;
use crate::consts::{FRAMES_PER_PACKET, LATENCY_FRAMES, MAX_BURST, SAMPLE_RATE};
use crate::rtp::{
    self, AudioHeader, Kind, NtpTime, RetransmitRequest, SyncPacket, TimingPacket, retransmit_reply,
};

/// What SETUP agreed on for one audio stream.
#[derive(Clone)] // Debug is redacted because of the key
pub struct StreamParams {
    /// The stream id.
    pub ssrc: u32,
    /// The first sequence number.
    pub first_seq: u16,
    /// The ChaCha20-Poly1305 key for audio packets (`shk`).
    pub audio_key: Key32,
    /// The wall-clock time of the first frame.
    pub start_ntp: NtpTime,
}

impl fmt::Debug for StreamParams {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StreamParams")
            .field("ssrc", &self.ssrc)
            .field("first_seq", &self.first_seq)
            .field("audio_key", &"<secret>")
            .field("start_ntp", &self.start_ntp)
            .finish()
    }
}

/// Decides which packets are due and builds them.
pub struct Streamer {
    params: StreamParams,
    packetizer: Packetizer,
    cipher: CounterCipher,
    next_index: u64,
    sync_sent: bool,
}

impl fmt::Debug for Streamer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Streamer")
            .field("next_index", &self.next_index)
            .finish_non_exhaustive()
    }
}

/// Packets of trailing silence: the latency in frames, rounded up (pyatv
/// `protocols/raop/protocols/__init__.py`, `StreamContext`: the speaker plays its buffer out).
const SILENCE_PACKETS: u64 = (LATENCY_FRAMES as u64).div_ceil(FRAMES_PER_PACKET as u64);

/// How far back a retransmit request may reach (§5.9).
const RETRANSMIT_WINDOW: u64 = 1_024;

/// Bytes of one finished packet: header, payload, tag, and the 8 nonce bytes.
const PACKET_LEN: usize = 12 + 1_408 + 16 + 8;

impl Streamer {
    /// A streamer at packet 0.
    pub fn new(params: StreamParams, packetizer: Packetizer) -> Self {
        let cipher = CounterCipher::new(params.audio_key.clone());
        Self {
            params,
            packetizer,
            cipher,
            next_index: 0,
            sync_sent: false,
        }
    }

    /// Packets in the whole play (clip plus trailing silence); None when it never ends.
    fn total_packets(&self) -> Option<u64> {
        self.packetizer.packets().map(|p| p + SILENCE_PACKETS)
    }

    /// When packet `n` is due: n × 352 / 44,100 s after the start.
    fn due_time(n: u64) -> Duration {
        let nanos =
            u128::from(n) * u128::from(FRAMES_PER_PACKET) * 1_000_000_000 / u128::from(SAMPLE_RATE);
        Duration::from_nanos(u64::try_from(nanos).unwrap_or(u64::MAX))
    }

    /// Sequence number of packet `n`; the 16-bit wrap is the point.
    fn seq_of(&self, n: u64) -> u16 {
        self.params.first_seq.wrapping_add(n as u16)
    }

    /// RTP time of packet `n`: starts at the latency (pyatv `StreamContext`), wraps at 2^32.
    fn rtp_of(n: u64) -> u32 {
        LATENCY_FRAMES.wrapping_add((n as u32).wrapping_mul(FRAMES_PER_PACKET))
    }

    /// Builds packet `n` and seals it under the next counter.
    /// Layout as pyatv `airplayv2.py`, `send_audio_packet`: header, ciphertext and tag with
    /// AAD = header bytes 4 to 11, then the nonce counter as 8 bytes little-endian.
    fn build(&mut self, n: u64) -> Vec<u8> {
        let header = AudioHeader {
            first: n == 0,
            seq: self.seq_of(n),
            timestamp: Self::rtp_of(n),
            ssrc: self.params.ssrc,
        }
        .encode();
        // Past the clip the packetizer has nothing: that is the trailing silence.
        let payload = self.packetizer.payload(n).unwrap_or([0u8; 1_408]);
        let counter = self.cipher.counter();
        let sealed = self.cipher.seal(&header[4..12], &payload);
        let mut out = Vec::with_capacity(PACKET_LEN);
        out.extend_from_slice(&header);
        out.extend_from_slice(&sealed);
        out.extend_from_slice(&counter.to_le_bytes());
        out
    }

    /// Every audio packet due by `elapsed` since the start, at most MAX_BURST. Packet n is due at
    /// n × 352 / 44,100 s. After the clip, LATENCY_FRAMES of silence follow (§2.2 step 11).
    /// A packet is header ‖ seal(audio_key, nonce(counter), aad = header[4..12], payload) ‖ counter as 8 bytes LE.
    pub fn due(&mut self, elapsed: Duration) -> Vec<Vec<u8>> {
        let mut out = Vec::new();
        while out.len() < MAX_BURST
            && !self.finished()
            && Self::due_time(self.next_index) <= elapsed
        {
            let n = self.next_index;
            out.push(self.build(n));
            self.next_index += 1;
        }
        out
    }

    /// When the next packet is due; None once finished.
    pub fn next_due(&self) -> Option<Duration> {
        if self.finished() {
            None
        } else {
            Some(Self::due_time(self.next_index))
        }
    }

    /// True once the clip and the trailing silence have been sent.
    pub fn finished(&self) -> bool {
        self.total_packets().is_some_and(|t| self.next_index >= t)
    }

    /// The sync packet for the current position: the first has 0x90, later ones 0x80.
    pub fn sync(&mut self) -> [u8; 20] {
        let rtp_now = self.rtp_time();
        let packet = SyncPacket {
            first: !self.sync_sent,
            rtp_minus_latency: rtp_now.wrapping_sub(LATENCY_FRAMES),
            ntp: self
                .params
                .start_ntp
                .add_frames(self.next_index * u64::from(FRAMES_PER_PACKET), SAMPLE_RATE),
            rtp_now,
        };
        self.sync_sent = true;
        packet.encode()
    }

    /// Replies to a datagram on the control port. Retransmits are rebuilt from the clip with a new counter;
    /// sequence numbers more than 1,024 packets old, and anything unknown, get no reply.
    pub fn on_control(&mut self, datagram: &[u8]) -> Vec<Vec<u8>> {
        if rtp::kind(datagram) != Kind::RetransmitRequest {
            return Vec::new();
        }
        let Ok(request) = RetransmitRequest::decode(datagram) else {
            return Vec::new();
        };
        let next_seq = self.next_seq();
        let mut replies = Vec::new();
        // The count comes from the network: the window caps the work as well as the answer.
        for k in 0..u64::from(request.count).min(RETRANSMIT_WINDOW) {
            let seq = request.first_seq.wrapping_add(k as u16);
            // How many packets back from the next one this sequence number is.
            let back = u64::from(next_seq.wrapping_sub(seq));
            if back == 0 || back > RETRANSMIT_WINDOW || back > self.next_index {
                continue; // not sent yet, too old, or from before the stream began
            }
            let packet = self.build(self.next_index - back);
            replies.push(retransmit_reply(&packet));
        }
        replies
    }

    /// Sequence number of the next packet (for FLUSH's RTP-Info).
    pub fn next_seq(&self) -> u16 {
        self.seq_of(self.next_index)
    }

    /// RTP time of the next packet (for FLUSH's RTP-Info).
    pub fn rtp_time(&self) -> u32 {
        Self::rtp_of(self.next_index)
    }

    /// How many audio packets have gone out.
    pub fn packets_sent(&self) -> u64 {
        self.next_index
    }
}

/// The answer to a datagram on the timing port, if it is a timing request.
/// pyatv `protocols/raop/protocols/__init__.py`, `TimingServer.datagram_received`.
pub fn timing_reply(datagram: &[u8], now: NtpTime) -> Option<[u8; 32]> {
    let request = TimingPacket::decode(datagram).ok()?;
    if request.reply {
        return None;
    }
    Some(rtp::timing_reply(&request, now).encode())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Repeat;
    use crate::audio::Clip;

    fn streamer() -> Streamer {
        let params = StreamParams {
            ssrc: 1,
            first_seq: 0,
            audio_key: Key32::from_bytes([7; 32]),
            start_ntp: NtpTime(0),
        };
        Streamer::new(
            params,
            Packetizer::new(Clip::silence(1000), Repeat::Forever),
        )
    }

    // 2^32 / 352 packets is too many to send in a test, so jump the index.
    #[test]
    fn timestamps_wrap_at_2_pow_32() {
        let mut s = streamer();
        s.next_index = (u64::from(u32::MAX) - u64::from(LATENCY_FRAMES)) / 352 + 1;
        let before = s.rtp_time();
        let pkts = s.due(Duration::from_secs(u32::MAX.into()));
        assert_eq!(pkts.len(), 32);
        let ts = |p: &Vec<u8>| AudioHeader::decode(p).map(|h| h.timestamp);
        assert_eq!(ts(&pkts[0]), Ok(before));
        assert!(
            pkts.iter()
                .any(|p| ts(p).is_ok_and(|t| t < 66_150 + 32 * 352)),
            "a timestamp wrapped"
        );
        assert_eq!(s.rtp_time(), Streamer::rtp_of(s.next_index));
    }
}
