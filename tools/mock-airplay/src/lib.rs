//! A fake AirPlay 2 speaker on 127.0.0.1: it pairs (transient), serves /info, takes SETUP, decrypts
//! audio and records every step as a `MockEvent`.
//!
//! It uses only the `plist`, `rtsp`, `rtp` and `consts` modules of `lar-airplay`, so a bug in the
//! sender's session code can't hide behind the same bug here.

mod receiver;
mod udp;

use std::net::{Ipv4Addr, SocketAddr};
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use anyhow::{Context, anyhow, bail};
use lar_airplay::rtp::RetransmitRequest;
use lar_hap::FixedRandom;
use tokio::net::{TcpListener, UdpSocket};
use tokio::task::{AbortHandle, JoinHandle};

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
        use serde_json::json;
        let value = match self {
            MockEvent::Connected => json!({"event": "connected"}),
            MockEvent::InfoServed { encrypted } => {
                json!({"event": "info_served", "encrypted": encrypted})
            }
            MockEvent::Paired => json!({"event": "paired"}),
            MockEvent::Setup1 { timing_port } => {
                json!({"event": "setup1", "timing_port": timing_port})
            }
            MockEvent::EventChannelConnected => json!({"event": "event_channel_connected"}),
            MockEvent::Setup2 {
                ct,
                audio_format,
                spf,
                shk_len,
            } => json!({
                "event": "setup2", "ct": ct, "audio_format": audio_format,
                "spf": spf, "shk_len": shk_len
            }),
            MockEvent::Record => json!({"event": "record"}),
            MockEvent::Flush { seq, rtptime } => {
                json!({"event": "flush", "seq": seq, "rtptime": rtptime})
            }
            MockEvent::Volume(db) => json!({"event": "volume", "db": db}),
            MockEvent::Feedback => json!({"event": "feedback"}),
            MockEvent::Teardown => json!({"event": "teardown"}),
            MockEvent::Audio {
                seq,
                timestamp,
                first,
            } => json!({"event": "audio", "seq": seq, "timestamp": timestamp, "first": first}),
            MockEvent::BadAudio => json!({"event": "bad_audio"}),
            MockEvent::Sync { first, rtp_now } => {
                json!({"event": "sync", "first": first, "rtp_now": rtp_now})
            }
            MockEvent::TimingReply => json!({"event": "timing_reply"}),
            MockEvent::RetransmitReply { seq } => {
                json!({"event": "retransmit_reply", "seq": seq})
            }
            MockEvent::Dropped => json!({"event": "dropped"}),
        };
        value.to_string()
    }
}

/// The UDP sockets and sender addresses of the stream that was set up last.
#[derive(Default)]
pub(crate) struct Live {
    /// The mock's own timing socket (it asks, the sender answers).
    pub(crate) timing_sock: Option<Arc<UdpSocket>>,
    /// The sender's timing port, from the first SETUP.
    pub(crate) sender_timing: Option<SocketAddr>,
    /// The sender answered a timing request since the last first SETUP. A real HomePod does not
    /// answer the second SETUP until it has (found on the Master HomePod, 2026-11-13).
    pub(crate) timing_answered: bool,
    /// The mock's own control socket.
    pub(crate) control_sock: Option<Arc<UdpSocket>>,
    /// The sender's control port, from the second SETUP.
    pub(crate) sender_control: Option<SocketAddr>,
}

/// Everything the tasks share.
pub(crate) struct Inner {
    pub(crate) addr: SocketAddr,
    pub(crate) name: String,
    pub(crate) model: String,
    pub(crate) initial_volume_db: f32,
    events: Mutex<Vec<MockEvent>>,
    audio: Mutex<Vec<(u16, Vec<u8>)>>,
    faults: Mutex<Vec<Fault>>,
    /// SETUPs still to be refused with 453.
    pub(crate) busy_left: AtomicU32,
    /// How many first SETUPs were accepted; 0 means the next one starts the first session.
    pub(crate) sessions: AtomicU64,
    pub(crate) live: Mutex<Live>,
    pub(crate) event_tx: Mutex<Option<tokio::sync::mpsc::Sender<receiver::EventCmd>>>,
    tasks: Mutex<Vec<JoinHandle<()>>>,
    /// Deterministic randomness for the SRP salt and private value: tests stay repeatable.
    pub(crate) rng: Arc<FixedRandom>,
}

/// Locks a mutex, ignoring poison (the data is plain values and stays usable).
pub(crate) fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Inner {
    /// Appends an event.
    pub(crate) fn record(&self, event: MockEvent) {
        lock(&self.events).push(event);
    }

    /// Appends a decrypted audio payload.
    pub(crate) fn record_audio(&self, seq: u16, payload: Vec<u8>) {
        lock(&self.audio).push((seq, payload));
    }

    /// The first fault for which `pick` gives a value.
    pub(crate) fn fault<T>(&self, pick: impl Fn(&Fault) -> Option<T>) -> Option<T> {
        lock(&self.faults).iter().find_map(pick)
    }

    /// True if any current fault satisfies `pred`.
    pub(crate) fn has_fault(&self, pred: impl Fn(&Fault) -> bool) -> bool {
        lock(&self.faults).iter().any(pred)
    }

    /// Spawns a task that `close` will stop. Returns a handle to stop it earlier.
    pub(crate) fn spawn(
        &self,
        fut: impl std::future::Future<Output = ()> + Send + 'static,
    ) -> AbortHandle {
        let handle = tokio::spawn(fut);
        let abort = handle.abort_handle();
        let mut tasks = lock(&self.tasks);
        tasks.retain(|h| !h.is_finished());
        tasks.push(handle);
        abort
    }

    fn reset_busy(&self, faults: &[Fault]) {
        let n = faults
            .iter()
            .find_map(|f| match f {
                Fault::BusyOnSetup(n) => Some(*n),
                _ => None,
            })
            .unwrap_or(0);
        self.busy_left.store(n, Ordering::SeqCst);
    }
}

/// A running fake speaker.
#[derive(Clone)]
pub struct MockReceiver {
    inner: Arc<Inner>,
}

impl MockReceiver {
    /// Binds 127.0.0.1:0.
    pub async fn start(cfg: MockConfig) -> anyhow::Result<Self> {
        Self::start_on(cfg, SocketAddr::from((Ipv4Addr::LOCALHOST, 0))).await
    }

    /// Like `start`, on a chosen address. Added by F0 so the binary's `--port` works (see the report).
    pub async fn start_on(cfg: MockConfig, addr: SocketAddr) -> anyhow::Result<Self> {
        let listener = TcpListener::bind(addr)
            .await
            .with_context(|| format!("can't listen on {addr}"))?;
        let addr = listener.local_addr()?;
        let inner = Arc::new(Inner {
            addr,
            name: cfg.name,
            model: cfg.model,
            initial_volume_db: cfg.initial_volume_db,
            events: Mutex::new(Vec::new()),
            audio: Mutex::new(Vec::new()),
            faults: Mutex::new(Vec::new()),
            busy_left: AtomicU32::new(0),
            sessions: AtomicU64::new(0),
            live: Mutex::new(Live::default()),
            event_tx: Mutex::new(None),
            tasks: Mutex::new(Vec::new()),
            rng: Arc::new(FixedRandom::new(0x42)),
        });
        inner.reset_busy(&cfg.faults);
        *lock(&inner.faults) = cfg.faults;
        inner.spawn(receiver::accept_loop(inner.clone(), listener));
        Ok(Self { inner })
    }

    /// Where the mock listens.
    pub fn addr(&self) -> SocketAddr {
        self.inner.addr
    }

    /// Everything recorded so far, in order.
    pub fn events(&self) -> Vec<MockEvent> {
        lock(&self.inner.events).clone()
    }

    /// Waits for an event that satisfies `pred`, and returns it.
    pub async fn wait_for(
        &self,
        pred: impl Fn(&MockEvent) -> bool,
        timeout: Duration,
    ) -> anyhow::Result<MockEvent> {
        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            if let Some(found) = lock(&self.inner.events).iter().find(|e| pred(e)) {
                return Ok(found.clone());
            }
            if tokio::time::Instant::now() >= deadline {
                bail!("timed out after {timeout:?} waiting for a mock event");
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }

    /// Decrypted audio payloads in arrival order, with their sequence numbers.
    pub fn audio(&self) -> Vec<(u16, Vec<u8>)> {
        lock(&self.inner.audio).clone()
    }

    /// Asks the sender to send packets again.
    pub async fn request_retransmit(&self, first_seq: u16, count: u16) -> anyhow::Result<()> {
        let (sock, to) = {
            let live = lock(&self.inner.live);
            (live.control_sock.clone(), live.sender_control)
        };
        let (Some(sock), Some(to)) = (sock, to) else {
            bail!("no stream is set up, so there is no control port to ask");
        };
        sock.send_to(&RetransmitRequest { first_seq, count }.encode(), to)
            .await?;
        Ok(())
    }

    /// Sends a timing request to the sender.
    pub async fn send_timing_request(&self) -> anyhow::Result<()> {
        let (sock, to) = {
            let live = lock(&self.inner.live);
            (live.timing_sock.clone(), live.sender_timing)
        };
        let (Some(sock), Some(to)) = (sock, to) else {
            bail!("no timing port is known yet");
        };
        sock.send_to(&udp::timing_request(), to).await?;
        Ok(())
    }

    /// Sends one request on the event channel and waits for its answer.
    pub async fn send_event(&self) -> anyhow::Result<u16> {
        let tx = lock(&self.inner.event_tx)
            .clone()
            .ok_or_else(|| anyhow!("there is no event channel"))?;
        let (reply, answer) = tokio::sync::oneshot::channel();
        tx.send(receiver::EventCmd { reply })
            .await
            .map_err(|_| anyhow!("the event channel is closed"))?;
        match tokio::time::timeout(Duration::from_secs(2), answer).await {
            Ok(Ok(result)) => result,
            Ok(Err(_)) => bail!("the event channel closed before it answered"),
            Err(_) => bail!("no answer on the event channel"),
        }
    }

    /// Replaces the faults.
    pub fn set_faults(&self, faults: Vec<Fault>) {
        self.inner.reset_busy(&faults);
        *lock(&self.inner.faults) = faults;
    }

    /// Stops listening and drops every connection.
    pub async fn close(&self) {
        // A task that was starting another one may add to the list, so go round until it is empty.
        loop {
            let handles: Vec<_> = std::mem::take(&mut *lock(&self.inner.tasks));
            if handles.is_empty() {
                break;
            }
            for h in &handles {
                h.abort();
            }
            // Wait until each task is gone, so its sockets are closed when this returns.
            for h in handles {
                let _ = h.await;
            }
        }
        *lock(&self.inner.live) = Live::default();
        *lock(&self.inner.event_tx) = None;
    }
}
