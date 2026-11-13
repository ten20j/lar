//! The streaming core, with no I/O: it decides which RTP packets are due and answers control
//! datagrams. Card ST writes the bodies.

use std::fmt;
use std::time::Duration;

use lar_hap::Key32;
use lar_hap::cipher::CounterCipher;

use crate::audio::Packetizer;
use crate::rtp::NtpTime;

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
#[allow(dead_code)] // the fields are read by the bodies of card ST
pub struct Streamer {
    params: StreamParams,
    packetizer: Packetizer,
    cipher: CounterCipher,
    next_index: u64,
}

impl fmt::Debug for Streamer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Streamer")
            .field("next_index", &self.next_index)
            .finish_non_exhaustive()
    }
}

impl Streamer {
    /// A streamer at packet 0.
    pub fn new(params: StreamParams, packetizer: Packetizer) -> Self {
        let cipher = CounterCipher::new(params.audio_key.clone());
        Self {
            params,
            packetizer,
            cipher,
            next_index: 0,
        }
    }

    /// Every audio packet due by `elapsed` since the start, at most MAX_BURST. Packet n is due at
    /// n × 352 / 44,100 s. After the clip, LATENCY_FRAMES of silence follow (§2.2 step 11).
    /// A packet is header ‖ seal(audio_key, nonce(counter), aad = header[4..12], payload) ‖ counter as 8 bytes LE.
    pub fn due(&mut self, elapsed: Duration) -> Vec<Vec<u8>> {
        let _ = elapsed;
        todo!("card ST")
    }

    /// When the next packet is due; None once finished.
    pub fn next_due(&self) -> Option<Duration> {
        todo!("card ST")
    }

    /// True once the clip and the trailing silence have been sent.
    pub fn finished(&self) -> bool {
        todo!("card ST")
    }

    /// The sync packet for the current position: the first has 0x90, later ones 0x80.
    pub fn sync(&mut self) -> [u8; 20] {
        todo!("card ST")
    }

    /// Replies to a datagram on the control port. Retransmits are rebuilt from the clip with a new counter;
    /// sequence numbers more than 1,024 packets old, and anything unknown, get no reply.
    pub fn on_control(&mut self, datagram: &[u8]) -> Vec<Vec<u8>> {
        let _ = datagram;
        todo!("card ST")
    }

    /// Sequence number of the next packet (for FLUSH's RTP-Info).
    pub fn next_seq(&self) -> u16 {
        todo!("card ST")
    }

    /// RTP time of the next packet (for FLUSH's RTP-Info).
    pub fn rtp_time(&self) -> u32 {
        todo!("card ST")
    }

    /// How many audio packets have gone out.
    pub fn packets_sent(&self) -> u64 {
        todo!("card ST")
    }
}

/// The answer to a datagram on the timing port, if it is a timing request.
pub fn timing_reply(datagram: &[u8], now: NtpTime) -> Option<[u8; 32]> {
    let _ = (datagram, now);
    todo!("card ST")
}
