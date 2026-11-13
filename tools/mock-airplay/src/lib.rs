//! A fake AirPlay 2 speaker on 127.0.0.1: it pairs (transient), serves /info, takes SETUP, decrypts
//! audio and records every step as a `MockEvent`. Card MK writes the bodies.
//!
//! It uses only the `plist`, `rtsp`, `rtp` and `consts` modules of `lar-airplay`, so a bug in the
//! sender's session code can't hide behind the same bug here.

use std::net::SocketAddr;
use std::time::Duration;

/// What the mock is and how it misbehaves.
#[derive(Clone, Debug)]
pub struct MockConfig {
    /// The speaker's name.
    pub name: String,
    /// Its model, for example "AudioAccessory5,1".
    pub model: String,
    /// The volume it starts at, in dB.
    pub initial_volume_db: f32,
    /// Faults to inject.
    pub faults: Vec<Fault>,
}

/// A way for the mock to misbehave.
#[derive(Clone, Debug, PartialEq)]
pub enum Fault {
    /// M2 carries this TLV error code.
    RefusePairing(u8),
    /// M4 carries a wrong proof (every time).
    WrongProof,
    /// Only on the first pairing of a connection.
    WrongProofOnce,
    /// The first n SETUPs get 453.
    BusyOnSetup(u32),
    /// On the first session only: closes TCP and stops reading UDP after n audio packets.
    DropAfterPackets(u64),
    /// Never answers POST /feedback.
    SilentFeedback,
    /// The first SETUP's eventPort refuses connections.
    NoEventChannel,
    /// Every response waits this long.
    SlowResponses(Duration),
}

/// Something the mock saw or did.
#[derive(Clone, Debug, PartialEq)]
pub enum MockEvent {
    /// A TCP connection arrived.
    Connected,
    /// GET /info was served.
    InfoServed {
        /// Whether the connection was already encrypted.
        encrypted: bool,
    },
    /// Pair-setup finished.
    Paired,
    /// The first SETUP.
    Setup1 {
        /// The timing port the sender announced.
        timing_port: u16,
    },
    /// The sender connected to the event channel.
    EventChannelConnected,
    /// The second SETUP.
    Setup2 {
        /// Compression type.
        ct: i64,
        /// Audio format.
        audio_format: i64,
        /// Samples per frame.
        spf: i64,
        /// Length of the stream key.
        shk_len: usize,
    },
    /// RECORD.
    Record,
    /// FLUSH.
    Flush {
        /// RTP-Info sequence number.
        seq: u16,
        /// RTP-Info time.
        rtptime: u32,
    },
    /// A volume change, in dB.
    Volume(f32),
    /// POST /feedback.
    Feedback,
    /// TEARDOWN.
    Teardown,
    /// A good audio packet.
    Audio {
        /// Sequence number.
        seq: u16,
        /// RTP timestamp.
        timestamp: u32,
        /// Marker bit.
        first: bool,
    },
    /// An audio packet that failed to decrypt.
    BadAudio,
    /// A sync packet.
    Sync {
        /// Extension bit.
        first: bool,
        /// The RTP time now.
        rtp_now: u32,
    },
    /// A timing reply was received.
    TimingReply,
    /// A retransmitted packet arrived.
    RetransmitReply {
        /// Its sequence number.
        seq: u16,
    },
    /// A fault dropped the connection.
    Dropped,
}

impl MockEvent {
    /// One line of JSON for the binary's output.
    pub fn to_json_line(&self) -> String {
        todo!("card MK")
    }
}

/// A running fake speaker.
#[derive(Clone)]
pub struct MockReceiver {
    #[allow(dead_code)] // read by the bodies of card MK
    inner: std::sync::Arc<Inner>,
}

#[allow(dead_code)] // the fields are read by the bodies of card MK
struct Inner {
    addr: SocketAddr,
    events: std::sync::Mutex<Vec<MockEvent>>,
}

impl MockReceiver {
    /// Binds 127.0.0.1:0.
    pub async fn start(cfg: MockConfig) -> anyhow::Result<Self> {
        let _ = cfg;
        todo!("card MK")
    }

    /// Like `start`, on a chosen address. Added by F0 so the binary's `--port` works (see the report).
    pub async fn start_on(cfg: MockConfig, addr: SocketAddr) -> anyhow::Result<Self> {
        let _ = (cfg, addr);
        todo!("card MK")
    }

    /// Where the mock listens.
    pub fn addr(&self) -> SocketAddr {
        todo!("card MK")
    }

    /// Everything recorded so far, in order.
    pub fn events(&self) -> Vec<MockEvent> {
        todo!("card MK")
    }

    /// Waits for an event that satisfies `pred`, and returns it.
    pub async fn wait_for(
        &self,
        pred: impl Fn(&MockEvent) -> bool,
        timeout: Duration,
    ) -> anyhow::Result<MockEvent> {
        let _ = (pred, timeout);
        todo!("card MK")
    }

    /// Decrypted audio payloads in arrival order, with their sequence numbers.
    pub fn audio(&self) -> Vec<(u16, Vec<u8>)> {
        todo!("card MK")
    }

    /// Asks the sender to send packets again.
    pub async fn request_retransmit(&self, first_seq: u16, count: u16) -> anyhow::Result<()> {
        let _ = (first_seq, count);
        todo!("card MK")
    }

    /// Sends a timing request to the sender.
    pub async fn send_timing_request(&self) -> anyhow::Result<()> {
        todo!("card MK")
    }

    /// Sends one request on the event channel and waits for its answer.
    pub async fn send_event(&self) -> anyhow::Result<u16> {
        todo!("card MK")
    }

    /// Replaces the faults.
    pub fn set_faults(&self, faults: Vec<Fault>) {
        let _ = faults;
        todo!("card MK")
    }

    /// Stops listening and drops every connection.
    pub async fn close(&self) {
        todo!("card MK")
    }
}
