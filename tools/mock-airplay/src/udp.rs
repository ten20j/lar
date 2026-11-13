//! The mock's UDP sockets: timing (it asks every second), control (sync in, retransmit replies in,
//! retransmit requests out) and data (sealed audio in).
//!
//! Packet layouts: pyatv `protocols/raop/packets.py` and `timing.py`; the audio packet is
//! header (12) | ChaCha20-Poly1305 sealed payload | the 8 counter bytes of the nonce
//! (pyatv `protocols/raop/protocols/airplayv2.py`, `send_audio_packet`; §2.2 step 9).

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use lar_airplay::rtp::{self, AudioHeader, Kind, NtpTime, SyncPacket, TimingPacket, timing_reply};
use lar_hap::Key32;
use lar_hap::cipher;
use tokio::net::UdpSocket;
use tokio::sync::Notify;

use crate::{Inner, MockEvent, lock};

/// Room for an audio packet (1,408 + 12 + 16 + 8 = 1,444 bytes) with plenty to spare.
const DATAGRAM_MAX: usize = 4096;

/// Wall-clock time as NTP time. Only differences matter to a timing exchange.
pub(crate) fn ntp_now() -> NtpTime {
    NtpTime::from_unix(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default(),
    )
}

/// A timing request as the speaker sends it (pyatv `timing.py`): sequence 7, our send time.
pub(crate) fn timing_request() -> [u8; 32] {
    TimingPacket {
        reply: false,
        seq: 7,
        reference: NtpTime(0),
        received: NtpTime(0),
        sent: ntp_now(),
    }
    .encode()
}

/// Binds a UDP socket on 127.0.0.1 with a free port.
pub(crate) async fn bind() -> std::io::Result<Arc<UdpSocket>> {
    Ok(Arc::new(UdpSocket::bind(("127.0.0.1", 0)).await?))
}

/// Asks the sender for timing once a second (the first at once) and records its replies.
pub(crate) async fn timing_task(inner: Arc<Inner>, sock: Arc<UdpSocket>) {
    let mut tick = tokio::time::interval(Duration::from_secs(1));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut buf = [0u8; DATAGRAM_MAX];
    loop {
        tokio::select! {
            _ = tick.tick() => {
                let to = lock(&inner.live).sender_timing;
                if let Some(to) = to {
                    // The sender may not listen yet; a lost request is replaced a second later.
                    let _ = sock.send_to(&timing_request(), to).await;
                }
            }
            got = sock.recv_from(&mut buf) => match got {
                Ok((n, from)) => on_timing(&inner, &sock, buf.get(..n).unwrap_or_default(), from).await,
                Err(_) => tokio::time::sleep(Duration::from_millis(20)).await,
            }
        }
    }
}

/// A datagram on the timing socket: a reply is recorded, a request is answered (pyatv `TimingServer`).
async fn on_timing(inner: &Inner, sock: &UdpSocket, packet: &[u8], from: SocketAddr) {
    let Ok(parsed) = TimingPacket::decode(packet) else {
        return;
    };
    if parsed.reply {
        lock(&inner.live).timing_answered = true;
        inner.record(MockEvent::TimingReply);
    } else {
        let _ = sock
            .send_to(&timing_reply(&parsed, ntp_now()).encode(), from)
            .await;
    }
}

/// Reads sync packets and retransmit replies on the control socket.
pub(crate) async fn control_task(inner: Arc<Inner>, sock: Arc<UdpSocket>) {
    let mut buf = [0u8; DATAGRAM_MAX];
    loop {
        let Ok((n, _)) = sock.recv_from(&mut buf).await else {
            tokio::time::sleep(Duration::from_millis(20)).await;
            continue;
        };
        let packet = buf.get(..n).unwrap_or_default();
        match rtp::kind(packet) {
            Kind::Sync => {
                if let Ok(sync) = SyncPacket::decode(packet) {
                    inner.record(MockEvent::Sync {
                        first: sync.first,
                        rtp_now: sync.rtp_now,
                    });
                }
            }
            Kind::RetransmitReply => {
                // 0x80 0xD6, then the original sequence number (rtp::retransmit_reply).
                if let Some(seq) = packet.get(2..4) {
                    inner.record(MockEvent::RetransmitReply {
                        seq: u16::from_be_bytes([seq[0], seq[1]]),
                    });
                }
            }
            _ => {}
        }
    }
}

/// What to do when the DropAfterPackets fault fires.
pub(crate) struct DropPlan {
    /// How many audio packets to take first.
    pub(crate) after: u64,
    /// Wakes the connection task, which then closes its TCP socket.
    pub(crate) connection: Arc<Notify>,
}

/// Decrypts audio packets and records them. With a `DropPlan` it stops after that many packets.
pub(crate) async fn audio_task(
    inner: Arc<Inner>,
    sock: Arc<UdpSocket>,
    key: Key32,
    plan: Option<DropPlan>,
) {
    let mut buf = [0u8; DATAGRAM_MAX];
    let mut taken = 0u64;
    loop {
        let Ok((n, _)) = sock.recv_from(&mut buf).await else {
            tokio::time::sleep(Duration::from_millis(20)).await;
            continue;
        };
        let packet = buf.get(..n).unwrap_or_default();
        if rtp::kind(packet) != Kind::Audio {
            continue;
        }
        match open_audio(&key, packet) {
            Some((header, payload)) => {
                inner.record(MockEvent::Audio {
                    seq: header.seq,
                    timestamp: header.timestamp,
                    first: header.first,
                });
                inner.record_audio(header.seq, payload);
            }
            None => inner.record(MockEvent::BadAudio),
        }
        taken += 1;
        if let Some(plan) = &plan
            && taken >= plan.after
        {
            inner.record(MockEvent::Dropped);
            plan.connection.notify_one();
            return;
        }
    }
}

/// header ‖ sealed payload ‖ 8 nonce bytes. The nonce is 4 zero bytes then those 8; the AAD is
/// header bytes 4 to 11 (pyatv `airplayv2.py`, `send_audio_packet`).
fn open_audio(key: &Key32, packet: &[u8]) -> Option<(AudioHeader, Vec<u8>)> {
    let header = AudioHeader::decode(packet).ok()?;
    let sealed_end = packet.len().checked_sub(8)?;
    let sealed = packet.get(12..sealed_end)?;
    if sealed.len() < cipher::TAG_LEN {
        return None;
    }
    let mut nonce = [0u8; 12];
    nonce
        .get_mut(4..)?
        .copy_from_slice(packet.get(sealed_end..)?);
    let plain = cipher::open(key, nonce, packet.get(4..12)?, sealed).ok()?;
    Some((header, plain))
}
