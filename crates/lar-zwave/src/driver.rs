//! The controller: start-up, event routing and the public handle (card DR).
//! `backup_nvm`, `include` and `exclude` delegate to `backup` and `inclusion`.
//!
//! Facts used (no code copied): the Serial API function layouts in `api`; SendData's transmit
//! options (ACK 0x01, AUTO_ROUTE 0x04, EXPLORE 0x20: Z-Wave JS `TransmitOptions`); the callback id
//! is never 0, because 0 means "no callback" (Host API Specification, SendData).

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU8, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::mpsc;
use tokio::time::Instant;
use tracing::debug;

use crate::api::{self, TxStatus};
use crate::cc::{
    self, Report, ids, parse_supervision_get, supervision_report_success,
    wake_up_no_more_information,
};
use crate::inclusion::{self, Included, InclusionUi, Removed};
use crate::security::bootstrap::GrantPolicy;
use crate::security::s2::{Encapsulated, KeyRef, Outcome, S2};
use crate::security::{Keys, Random, SecurityClass};
use crate::serial::frame::Frame;
use crate::serial::link::{Expect, Link, Timings};
use crate::serial::port::SerialPort;
use crate::{Error, HomeId, NodeId, backup};

/// How to open the stick.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ControllerConfig {
    /// The serial port.
    pub port: PathBuf,
    /// The S2 keys Lar has.
    pub keys: Keys,
    /// D63: known classes; others are learned by trying each key.
    pub security: BTreeMap<NodeId, SecurityClass>,
    /// Link layer timings.
    pub timings: Timings,
}

/// What the stick told us at start-up.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ControllerInfo {
    /// The network's home id.
    pub home_id: HomeId,
    /// The controller's own node id.
    pub own_node: NodeId,
    /// The library text, such as "Z-Wave 7.21".
    pub library: String,
    /// Chip type and version.
    pub chip: (u8, u8),
    /// Manufacturer id.
    pub manufacturer_id: u16,
    /// Product type.
    pub product_type: u16,
    /// Product id.
    pub product_id: u16,
    /// The RF region, if the stick reports it.
    pub rf_region: Option<u8>,
    /// Every node in the stick's memory.
    pub nodes: Vec<NodeInfo>,
}

/// A node as the stick knows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NodeInfo {
    /// The node id.
    pub id: NodeId,
    /// The node listens all the time.
    pub listening: bool,
    /// The node wakes for beams (FLiRS).
    pub frequent_listening: bool,
    /// Generic device class.
    pub generic: u8,
    /// Specific device class.
    pub specific: u8,
}

/// What the driver counted for one node.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NodeStats {
    /// The node id.
    pub id: NodeId,
    /// The node's security class, if known.
    pub class: Option<SecurityClass>,
    /// When the node last spoke, in any way.
    pub last_heard: Option<tokio::time::Instant>,
    /// Frames received.
    pub frames: u64,
    /// Frames that could not be decrypted.
    pub decrypt_failures: u64,
    /// Plain frames dropped because the node is known to use S2.
    pub plain_dropped: u64,
    /// Replies to the node that failed.
    pub replies_failed: u64,
}

/// One per frame from a node.
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// A report from a node.
    Report {
        /// The node.
        node: NodeId,
        /// The class the frame was protected with; `None` if unprotected.
        class: Option<SecurityClass>,
        /// The report.
        report: Report,
    },
    /// The node spoke, but there was no report to pass on (nonces, unused commands, dropped plain frames).
    Heard {
        /// The node.
        node: NodeId,
    },
    /// A frame from the node could not be decrypted.
    Undecryptable {
        /// The node.
        node: NodeId,
        /// Why, for the log.
        reason: String,
    },
}

/// One command heard from a node, for tools that want the frames themselves (`zwave-cli watch
/// --capture`). Frames the pairing code takes over (see `route_node`) are not shown here.
///
/// `wire` is the command as it arrived: for an encrypted frame, the S2 ciphertext with its
/// headers. `plain` is the inner command after S2 was removed (and before Supervision is
/// removed), set only when decryption worked; `key` then says which key did it, and is `None`
/// for a frame that was not encrypted. Decrypted bytes are private: never log them above `trace`.
#[derive(Clone, PartialEq, Eq)]
pub struct RawFrame {
    /// The node that sent the frame.
    pub node: NodeId,
    /// Signal strength in dBm, if the stick reported it.
    pub rssi: Option<i8>,
    /// The command as it arrived.
    pub wire: Vec<u8>,
    /// The inner command after S2, when decryption worked.
    pub plain: Option<Vec<u8>>,
    /// The key that decrypted the frame, if one did.
    pub key: Option<KeyRef>,
}

impl std::fmt::Debug for RawFrame {
    // Lengths only: `plain` is decrypted sensor data (rule 6).
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RawFrame")
            .field("node", &self.node)
            .field("rssi", &self.rssi)
            .field("wire_len", &self.wire.len())
            .field("plain_len", &self.plain.as_ref().map(Vec::len))
            .field("key", &self.key)
            .finish()
    }
}

/// Serial API Setup sub-command: choose the node id size.
const SETUP_NODE_ID_TYPE: u8 = 0x80;
/// Serial API Setup sub-command: read the RF region.
const SETUP_GET_RF_REGION: u8 = 0x20;
/// Transmit options: ACK, AUTO_ROUTE and EXPLORE (D65).
const TX_OPTIONS: u8 = 0x25;
/// How long a frame waits for a Nonce Report before it is given up (the sensor may be asleep).
const NONCE_WAIT: Duration = Duration::from_secs(10);
/// How many events may wait for the reader.
const EVENT_QUEUE: usize = 256;
/// How many raw frames may wait for the subscriber. A full queue drops the new frame (counted),
/// because a slow capture file must never slow the driver down.
const RAW_QUEUE: usize = 256;

/// What the driver counts for one node.
#[derive(Default)]
struct Counters {
    last_heard: Option<Instant>,
    frames: u64,
    decrypt_failures: u64,
    plain_dropped: u64,
    replies_failed: u64,
}

/// Frames for one node that wait because a Nonce Report is on its way.
#[derive(Default)]
struct Outbox {
    waiting_since: Option<Instant>,
    queue: VecDeque<Vec<u8>>,
}

/// Locks a std mutex; a panic elsewhere must not stop the driver.
fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// The callback id after `c`: 1..=255, never 0 (0 means "no callback").
fn after(c: u8) -> u8 {
    c.checked_add(1).unwrap_or(1)
}

/// Names the start-up step that failed.
fn at(step: &'static str, e: Error) -> Error {
    match e {
        Error::Timeout(_) => Error::Timeout(step),
        Error::Rejected(_) => Error::Rejected(step),
        Error::Protocol(m) => Error::Protocol(format!("{step}: {m}")),
        other => other,
    }
}

/// What a [`Controller`] shares between its clones. The `pub(crate)` parts are the hooks card IN
/// uses: `link`, `s2`, `info`, `route_node`, `subscribe_status`, `send_plain`, `send_secure`
/// and `set_class`.
pub(crate) struct Inner {
    /// The link to the stick; `backup` and `inclusion` use it.
    pub(crate) link: Link,
    /// The S2 state of every node. Never hold this guard across an `.await`.
    pub(crate) s2: Mutex<S2>,
    /// What the stick said at start-up.
    pub(crate) info: ControllerInfo,
    /// The network keys Lar has; pairing hands them to the node (card IN).
    pub(crate) keys: Keys,
    stats: Mutex<BTreeMap<NodeId, Counters>>,
    next_callback: AtomicU8,
    /// Keeps frames to the stick in order: an S2 frame must leave in the order its nonce was drawn.
    tx_gate: tokio::sync::Mutex<()>,
    outbox: Mutex<HashMap<NodeId, Outbox>>,
    route: Mutex<Option<(NodeId, mpsc::UnboundedSender<Vec<u8>>)>>,
    status: Mutex<Option<mpsc::UnboundedSender<Frame>>>,
    raw: Mutex<Option<mpsc::Sender<RawFrame>>>,
    raw_dropped: AtomicU64,
}

/// While alive, frames from one node go to the pairing code instead of the event stream.
pub(crate) struct RouteGuard(Arc<Inner>);

impl Drop for RouteGuard {
    fn drop(&mut self) {
        *lock(&self.0.route) = None;
    }
}

/// While alive, Add/Remove Node status frames from the stick go to the pairing code.
pub(crate) struct StatusGuard(Arc<Inner>);

impl Drop for StatusGuard {
    fn drop(&mut self) {
        *lock(&self.0.status) = None;
    }
}

impl Inner {
    /// Sends the raw commands of `node` (before S2 is removed, so Nonce Gets and KEX frames
    /// too) to the returned receiver, until the guard drops. The node still counts as heard, but
    /// it gives no `Event`. Replaces an earlier route.
    pub(crate) fn route_node(
        self: &Arc<Self>,
        node: NodeId,
    ) -> (mpsc::UnboundedReceiver<Vec<u8>>, RouteGuard) {
        let (tx, rx) = mpsc::unbounded_channel();
        *lock(&self.route) = Some((node, tx));
        (rx, RouteGuard(self.clone()))
    }

    /// Sends every request frame from the stick that is not an application command
    /// (Add/Remove Node status, application updates) to the returned receiver, until the guard
    /// drops. With no subscriber such frames are dropped with a debug line.
    pub(crate) fn subscribe_status(
        self: &Arc<Self>,
    ) -> (mpsc::UnboundedReceiver<Frame>, StatusGuard) {
        let (tx, rx) = mpsc::unbounded_channel();
        *lock(&self.status) = Some(tx);
        (rx, StatusGuard(self.clone()))
    }

    /// Shows a frame to the raw subscriber, if there is one. With none, nothing is cloned.
    fn tap(
        &self,
        node: NodeId,
        rssi: Option<i8>,
        wire: &[u8],
        plain: Option<&[u8]>,
        key: Option<KeyRef>,
    ) {
        let Some(tx) = lock(&self.raw).clone() else {
            return;
        };
        let frame = RawFrame {
            node,
            rssi,
            wire: wire.to_vec(),
            plain: plain.map(<[u8]>::to_vec),
            key,
        };
        if tx.try_send(frame).is_err() {
            self.raw_dropped.fetch_add(1, Ordering::Relaxed);
        }
    }

    /// D63: records a node's class; plain reports from it are dropped from now on.
    pub(crate) fn set_class(&self, node: NodeId, class: SecurityClass) {
        lock(&self.s2).set_class(node, class);
    }

    fn next_callback_id(&self) -> u8 {
        let old = self
            .next_callback
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |c| Some(after(c)))
            .unwrap_or(0); // the closure always answers Some
        after(old)
    }

    fn count(&self, node: NodeId, f: impl FnOnce(&mut Counters)) {
        f(lock(&self.stats).entry(node).or_default());
    }

    fn heard(&self, node: NodeId) {
        self.count(node, |c| {
            c.frames += 1;
            c.last_heard = Some(Instant::now());
        });
    }

    /// One SendData, to the end of its callback. The caller holds `tx_gate`.
    async fn transmit(&self, node: NodeId, command: &[u8]) -> Result<(), Error> {
        let result = async {
            let id = self.next_callback_id();
            let reply = self
                .link
                .request(
                    api::send_data(node, command, TX_OPTIONS, id),
                    Expect::ResponseThenCallback { callback_id: id },
                )
                .await?;
            let response = reply
                .response
                .ok_or_else(|| Error::Protocol("no response to SendData".into()))?;
            if !api::parse_send_data_response(&response)? {
                return Err(Error::Rejected("a frame to a node (the stick refused it)"));
            }
            let callback = reply
                .callback
                .ok_or_else(|| Error::Protocol("no callback for SendData".into()))?;
            let (_, status) = api::parse_send_data_callback(&callback)?;
            if status != TxStatus::Ok {
                debug!("node {node}: SendData ended with {status:?}");
                return Err(Error::Rejected(
                    "a frame to a node (it did not acknowledge)",
                ));
            }
            Ok(())
        }
        .await;
        if let Err(e) = &result {
            debug!("a frame to node {node} failed: {e}");
            self.count(node, |c| c.replies_failed += 1);
        }
        result
    }

    /// Sends a command as it is (plain commands, and S2 frames already built, such as Nonce Reports).
    pub(crate) async fn send_plain(&self, node: NodeId, command: &[u8]) -> Result<(), Error> {
        let _gate = self.tx_gate.lock().await;
        self.transmit(node, command).await
    }

    /// Sends a command inside S2, with the node's current key. If no SPAN exists, sends a Nonce
    /// Get and holds the command (and any that follow) until the Nonce Report comes (D64); the
    /// result then says only that the Nonce Get went out.
    pub(crate) async fn send_secure(&self, node: NodeId, command: &[u8]) -> Result<(), Error> {
        {
            let mut boxes = lock(&self.outbox);
            let ob = boxes.entry(node).or_default();
            match ob.waiting_since {
                Some(t) if t.elapsed() < NONCE_WAIT => {
                    ob.queue.push_back(command.to_vec());
                    return Ok(());
                }
                Some(_) => {
                    // The Nonce Report never came; give up on what waited.
                    let lost = ob.queue.len() as u64 + 1;
                    ob.waiting_since = None;
                    ob.queue.clear();
                    drop(boxes);
                    self.count(node, |c| c.replies_failed += lost);
                }
                None => {}
            }
        }
        self.encapsulate_and_send(node, command).await
    }

    async fn encapsulate_and_send(&self, node: NodeId, command: &[u8]) -> Result<(), Error> {
        let _gate = self.tx_gate.lock().await;
        let made = lock(&self.s2).encapsulate(node, command);
        match made {
            Ok(Encapsulated::Frame(frame)) => self.transmit(node, &frame).await,
            Ok(Encapsulated::NeedNonce(nonce_get)) => {
                // Marked before sending, so the Nonce Report cannot arrive unnoticed.
                lock(&self.outbox).entry(node).or_default().waiting_since = Some(Instant::now());
                let sent = self.transmit(node, &nonce_get).await;
                if sent.is_err() {
                    lock(&self.outbox).entry(node).or_default().waiting_since = None;
                }
                sent
            }
            Err(e) => {
                debug!("cannot encrypt for node {node}: {e}");
                self.count(node, |c| c.replies_failed += 1);
                Err(Error::Rejected("an S2 frame (no key or too long)"))
            }
        }
    }

    /// A Nonce Report came: send the frame that waited, then the rest of the queue.
    async fn nonce_arrived(&self, node: NodeId, resend: Option<Vec<u8>>) {
        lock(&self.outbox).entry(node).or_default().waiting_since = None;
        if let Some(frame) = resend {
            let _ = self.send_plain(node, &frame).await;
        }
        loop {
            let next = {
                let mut boxes = lock(&self.outbox);
                let ob = boxes.entry(node).or_default();
                if ob.waiting_since.is_some() {
                    None
                } else {
                    ob.queue.pop_front()
                }
            };
            let Some(command) = next else { break };
            let _ = self.encapsulate_and_send(node, &command).await;
        }
    }

    /// A reply to a node, in the same protection as the frame it answers.
    async fn reply(&self, node: NodeId, command: &[u8], secure: bool) {
        // The failure is counted and logged inside; it never stops the driver (D65).
        let _ = if secure {
            self.send_secure(node, command).await
        } else {
            self.send_plain(node, command).await
        };
    }

    /// Handles one request frame from the stick. `false`: the event reader is gone.
    async fn on_frame(&self, frame: Frame, events: &mpsc::Sender<Event>) -> bool {
        let is_app = matches!(
            frame.func,
            api::func::APPLICATION_COMMAND_HANDLER | api::func::BRIDGE_APPLICATION_COMMAND_HANDLER
        );
        if !is_app {
            let sub = lock(&self.status).clone();
            match sub {
                Some(tx) => {
                    let _ = tx.send(frame);
                }
                None => debug!("frame 0x{:02X} from the stick, nobody listens", frame.func),
            }
            return true;
        }
        let cmd = match api::parse_application_command(&frame) {
            Ok(c) => c,
            Err(e) => {
                debug!("unreadable application command: {e}");
                return true;
            }
        };
        let node = cmd.source;
        self.heard(node);
        let routed = {
            let route = lock(&self.route);
            match route.as_ref() {
                Some((n, tx)) if *n == node => Some(tx.clone()),
                _ => None,
            }
        };
        if let Some(tx) = routed
            && tx.send(cmd.payload.clone()).is_ok()
        {
            return true;
        }
        self.process(node, cmd.rssi, &cmd.payload, events).await
    }

    /// Turns one command from a node into exactly one event, after sending what the node needs.
    async fn process(
        &self,
        node: NodeId,
        rssi: Option<i8>,
        payload: &[u8],
        ev: &mpsc::Sender<Event>,
    ) -> bool {
        if payload.first() == Some(&ids::SECURITY_2) {
            return self.process_s2(node, rssi, payload, ev).await;
        }
        self.tap(node, rssi, payload, None, None);
        if lock(&self.s2).class_of(node).is_some() {
            // D64: nobody can fake a state without the key.
            self.count(node, |c| c.plain_dropped += 1);
            debug!("dropped a plain frame from node {node}, which uses S2");
            return ev.send(Event::Heard { node }).await.is_ok();
        }
        self.deal(node, payload, None, ev).await
    }

    async fn process_s2(
        &self,
        node: NodeId,
        rssi: Option<i8>,
        payload: &[u8],
        ev: &mpsc::Sender<Event>,
    ) -> bool {
        let outcome = lock(&self.s2).receive(node, payload);
        match &outcome {
            Outcome::Decrypted { key, plain } => {
                self.tap(node, rssi, payload, Some(plain), Some(*key));
            }
            _ => self.tap(node, rssi, payload, None, None),
        }
        match outcome {
            Outcome::Decrypted { key, plain } => {
                let class = match key {
                    KeyRef::Class(c) => Some(c),
                    KeyRef::Temp => None,
                };
                if let Some(c) = class {
                    let mut s2 = lock(&self.s2);
                    if s2.class_of(node).is_none() {
                        // Learned by trying each key (D63).
                        s2.set_class(node, c);
                    }
                }
                self.deal(node, &plain, class, ev).await
            }
            Outcome::Reply(nonce_report) => {
                let _ = self.send_plain(node, &nonce_report).await;
                ev.send(Event::Heard { node }).await.is_ok()
            }
            Outcome::Resend(frame) => {
                self.nonce_arrived(node, Some(frame)).await;
                ev.send(Event::Heard { node }).await.is_ok()
            }
            Outcome::SpanReady => {
                self.nonce_arrived(node, None).await;
                ev.send(Event::Heard { node }).await.is_ok()
            }
            Outcome::NotEncrypted(_) | Outcome::Ignored(_) => {
                ev.send(Event::Heard { node }).await.is_ok()
            }
            Outcome::Failed { reason, reply } => {
                self.count(node, |c| c.decrypt_failures += 1);
                debug!("node {node}: cannot decrypt: {reason}");
                if let Some(nonce_report) = reply {
                    let _ = self.send_plain(node, &nonce_report).await;
                }
                ev.send(Event::Undecryptable { node, reason }).await.is_ok()
            }
        }
    }

    /// Reads a command that is plain or already decrypted, answers it (D65) and reports it.
    async fn deal(
        &self,
        node: NodeId,
        command: &[u8],
        class: Option<SecurityClass>,
        ev: &mpsc::Sender<Event>,
    ) -> bool {
        let secure = class.is_some();
        let mut inner = command.to_vec();
        if command.first() == Some(&ids::SUPERVISION) {
            match parse_supervision_get(command) {
                Ok(Some(get)) => {
                    // The Supervision Report goes out first, in the same protection.
                    self.reply(node, &supervision_report_success(get.session_id), secure)
                        .await;
                    inner = get.inner;
                }
                Ok(None) => return ev.send(Event::Heard { node }).await.is_ok(),
                Err(e) => {
                    debug!("node {node}: bad Supervision Get: {e}");
                    return ev.send(Event::Heard { node }).await.is_ok();
                }
            }
        }
        match cc::parse(&inner) {
            Ok(Some(report)) => {
                let wake = report == Report::WakeUpNotification;
                let event = Event::Report {
                    node,
                    class,
                    report,
                };
                let alive = ev.send(event).await.is_ok();
                if wake {
                    // The event first, then let the sensor sleep again.
                    self.reply(node, &wake_up_no_more_information(), secure)
                        .await;
                }
                alive
            }
            Ok(None) => ev.send(Event::Heard { node }).await.is_ok(),
            Err(e) => {
                debug!("node {node}: unreadable command: {e}");
                ev.send(Event::Heard { node }).await.is_ok()
            }
        }
    }
}

/// A handle to an open stick. Cheap to clone.
#[derive(Clone)]
pub struct Controller {
    pub(crate) inner: Arc<Inner>,
}

impl Controller {
    /// Opens the port and runs the start-up sequence (card DR). Talks to no node.
    pub async fn open(
        cfg: ControllerConfig,
        rng: Arc<dyn Random>,
    ) -> Result<(Controller, mpsc::Receiver<Event>), Error> {
        let port = SerialPort::open(&cfg.port)?;
        Self::open_stream(port, cfg, rng).await
    }

    /// The same over any byte stream: tests and `mock-zwave`.
    pub async fn open_stream<S>(
        stream: S,
        cfg: ControllerConfig,
        rng: Arc<dyn Random>,
    ) -> Result<(Controller, mpsc::Receiver<Event>), Error>
    where
        S: AsyncRead + AsyncWrite + Send + 'static,
    {
        let (link, frames) = Link::spawn(stream, cfg.timings);
        let info = match start_up(&link).await {
            Ok(info) => info,
            Err(e) => {
                link.close().await;
                return Err(e);
            }
        };
        let mut s2 = S2::new(info.own_node, info.home_id, &cfg.keys, rng);
        for (node, class) in &cfg.security {
            s2.set_class(*node, *class);
        }
        let inner = Arc::new(Inner {
            link,
            s2: Mutex::new(s2),
            info,
            keys: cfg.keys.clone(),
            stats: Mutex::new(BTreeMap::new()),
            next_callback: AtomicU8::new(0),
            tx_gate: tokio::sync::Mutex::new(()),
            outbox: Mutex::new(HashMap::new()),
            route: Mutex::new(None),
            status: Mutex::new(None),
            raw: Mutex::new(None),
            raw_dropped: AtomicU64::new(0),
        });
        let (events, event_rx) = mpsc::channel(EVENT_QUEUE);
        tokio::spawn(receive_loop(inner.clone(), frames, events));
        Ok((Controller { inner }, event_rx))
    }

    /// What the stick said at start-up.
    pub fn info(&self) -> ControllerInfo {
        self.inner.info.clone()
    }

    /// Sends a copy of every command heard from a node to the returned receiver (see
    /// [`RawFrame`]). A later call replaces the earlier subscriber. With no subscriber the driver
    /// does no extra work. The queue is bounded: when the reader falls behind, new frames are
    /// dropped and counted in [`Controller::raw_dropped`], so the driver never waits for it.
    pub fn subscribe_raw(&self) -> mpsc::Receiver<RawFrame> {
        let (tx, rx) = mpsc::channel(RAW_QUEUE);
        *lock(&self.inner.raw) = Some(tx);
        rx
    }

    /// How many raw frames were dropped because the subscriber was too slow.
    pub fn raw_dropped(&self) -> u64 {
        self.inner.raw_dropped.load(Ordering::Relaxed)
    }

    /// Counters for every node heard from so far.
    pub async fn stats(&self) -> Vec<NodeStats> {
        let counters: Vec<_> = lock(&self.inner.stats)
            .iter()
            .map(|(id, c)| {
                (
                    *id,
                    c.last_heard,
                    c.frames,
                    c.decrypt_failures,
                    c.plain_dropped,
                    c.replies_failed,
                )
            })
            .collect();
        let s2 = lock(&self.inner.s2);
        counters
            .into_iter()
            .map(
                |(id, last_heard, frames, decrypt_failures, plain_dropped, replies_failed)| {
                    NodeStats {
                        id,
                        class: s2.class_of(id),
                        last_heard,
                        frames,
                        decrypt_failures,
                        plain_dropped,
                        replies_failed,
                    }
                },
            )
            .collect()
    }

    /// D69: reads the stick's NVM. The body is `backup::read_nvm` (card BK).
    pub async fn backup_nvm(
        &self,
        progress: &(dyn Fn(usize, usize) + Send + Sync),
    ) -> Result<Vec<u8>, Error> {
        backup::read_nvm(&self.inner.link, progress).await
    }

    /// D62, D65: pairs one device. The body is `inclusion::include` (card IN).
    pub async fn include(
        &self,
        policy: GrantPolicy,
        wait: Duration,
        ui: &dyn InclusionUi,
    ) -> Result<Included, Error> {
        inclusion::include(self, policy, wait, ui).await
    }

    /// D62: removes one device. The body is `inclusion::exclude` (card IN).
    pub async fn exclude(&self, wait: Duration, ui: &dyn InclusionUi) -> Result<Removed, Error> {
        inclusion::exclude(self, wait, ui).await
    }

    /// D125: restarts the stick's Z-Wave chip, for a radio that stopped hearing nodes. The
    /// stick keeps its network. Close the controller afterwards and open it again once the chip
    /// is back: the reply to the old start-up is no longer valid.
    pub async fn soft_reset(&self) -> Result<(), Error> {
        let _gate = self.inner.tx_gate.lock().await;
        self.inner
            .link
            .request(api::soft_reset(), Expect::AckOnly)
            .await
            .map(|_| ())
    }

    /// Closes the port; the event receiver then ends.
    pub async fn close(&self) {
        self.inner.link.close().await;
    }
}

/// Reads frames from the stick until the link closes or the event reader is gone.
async fn receive_loop(
    inner: Arc<Inner>,
    mut frames: mpsc::Receiver<Frame>,
    events: mpsc::Sender<Event>,
) {
    while let Some(frame) = frames.recv().await {
        if !inner.on_frame(frame, &events).await {
            break;
        }
    }
    // Ends the event stream for the reader; a reader that left first needs the link closed too.
    inner.link.close().await;
}

/// One request that expects one response frame; failures name the step.
async fn ask(link: &Link, step: &'static str, frame: Frame) -> Result<Frame, Error> {
    let reply = link
        .request(frame, Expect::Response)
        .await
        .map_err(|e| at(step, e))?;
    reply
        .response
        .ok_or_else(|| Error::Protocol(format!("{step}: no response")))
}

/// The start-up sequence (card DR). The link has already sent its NAK.
async fn start_up(link: &Link) -> Result<ControllerInfo, Error> {
    let r = ask(
        link,
        "Get Serial API Capabilities",
        api::get_serial_api_capabilities(),
    )
    .await?;
    let caps =
        api::parse_serial_api_capabilities(&r).map_err(|e| at("Get Serial API Capabilities", e))?;
    let r = ask(link, "Get Version", api::get_version()).await?;
    let version = api::parse_version(&r).map_err(|e| at("Get Version", e))?;
    let r = ask(
        link,
        "Get Controller Capabilities",
        api::get_controller_capabilities(),
    )
    .await?;
    api::parse_controller_capabilities(&r).map_err(|e| at("Get Controller Capabilities", e))?;
    let r = ask(link, "Get Init Data", api::get_init_data()).await?;
    let init = api::parse_init_data(&r).map_err(|e| at("Get Init Data", e))?;

    let mut rf_region = None;
    if caps.supported.contains(&api::func::SERIAL_API_SETUP) {
        let r = ask(link, "Serial API Setup (list)", api::setup_supported()).await?;
        let setup = api::parse_setup_supported(&r).map_err(|e| at("Serial API Setup (list)", e))?;
        if setup.contains(&SETUP_NODE_ID_TYPE) {
            let r = ask(
                link,
                "Serial API Setup (8-bit node ids)",
                api::setup_node_id_type_8bit(),
            )
            .await?;
            if !api::parse_setup_ok(&r).map_err(|e| at("Serial API Setup (8-bit node ids)", e))? {
                return Err(Error::Rejected("Serial API Setup (8-bit node ids)"));
            }
        }
        if setup.contains(&SETUP_GET_RF_REGION) {
            let r = ask(link, "Serial API Setup (RF region)", api::setup_rf_region()).await?;
            rf_region = Some(
                api::parse_setup_rf_region(&r)
                    .map_err(|e| at("Serial API Setup (RF region)", e))?,
            );
        }
    }

    // After the switch to 8-bit node ids: a stick left in 16-bit mode (as Z-Wave JS left Jim's)
    // answers Memory Get Id and Get Node Protocol Info in the other layout before it.
    let r = ask(link, "Memory Get Id", api::memory_get_id()).await?;
    let (home_id, own_node) = api::parse_memory_get_id(&r).map_err(|e| at("Memory Get Id", e))?;

    let r = ask(link, "Set RF Receive Mode", api::set_rf_receive_mode(true)).await?;
    if !api::parse_rf_receive_mode(&r).map_err(|e| at("Set RF Receive Mode", e))? {
        return Err(Error::Rejected("Set RF Receive Mode (radio on)"));
    }

    let mut ids = init.nodes.clone();
    ids.sort_unstable();
    ids.dedup();
    let mut nodes = Vec::with_capacity(ids.len());
    for id in ids {
        let r = ask(
            link,
            "Get Node Protocol Info",
            api::get_node_protocol_info(id),
        )
        .await?;
        let p = api::parse_node_protocol_info(&r).map_err(|e| at("Get Node Protocol Info", e))?;
        nodes.push(NodeInfo {
            id,
            listening: p.listening,
            frequent_listening: p.frequently_listening,
            generic: p.generic,
            specific: p.specific,
        });
    }

    Ok(ControllerInfo {
        home_id,
        own_node,
        library: version.library,
        chip: (init.chip_type, init.chip_version),
        manufacturer_id: caps.manufacturer_id,
        product_type: caps.product_type,
        product_id: caps.product_id,
        rf_region,
        nodes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::HomeId;
    use crate::security::{FixedRandom, NetworkKey};
    use crate::testing::SimNode;
    use mock_zwave::{MockConfig, MockNode, MockStick};

    #[test]
    fn callback_ids_skip_zero() {
        assert_eq!(after(0), 1);
        assert_eq!(after(254), 255);
        assert_eq!(after(255), 1);
    }

    /// Two commands sent while no SPAN exists: one Nonce Get goes out, and both commands
    /// arrive after the Nonce Report, in order.
    #[tokio::test]
    async fn commands_wait_for_the_nonce_and_stay_in_order() {
        let key = |n: u8| NetworkKey::from_hex(&format!("{n:02x}").repeat(16)).unwrap();
        let keys = Keys {
            s2_authenticated: Some(key(0x33)),
            ..Keys::default()
        };
        let (stick, io) = MockStick::spawn(MockConfig {
            home_id: 7,
            own_node: 1,
            library: "Z-Wave 7.21".into(),
            chip: (7, 0),
            nodes: vec![MockNode {
                id: 9,
                listening: false,
                generic: 7,
                specific: 1,
                nif: vec![],
            }],
            nvm: vec![],
            supports_node_id_setup: true,
            supports_nvm_ext: false,
        });
        let cfg = ControllerConfig {
            port: "mock".into(),
            keys: keys.clone(),
            security: BTreeMap::from([(9, SecurityClass::S2Authenticated)]),
            timings: Timings::default(),
        };
        let (ctrl, mut events) = Controller::open_stream(io, cfg, Arc::new(FixedRandom::new(1)))
            .await
            .unwrap();
        let node = SimNode::new(
            9,
            1,
            HomeId(7),
            &keys,
            SecurityClass::S2Authenticated,
            Arc::new(FixedRandom::new(0x70)),
        );
        stick.set_responder(9, node.responder());
        let first = vec![0x84, 0x08];
        let second = vec![0x80, 0x02];
        ctrl.inner.send_secure(9, &first).await.unwrap();
        ctrl.inner.send_secure(9, &second).await.unwrap();
        for _ in 0..200 {
            if node.received().len() == 2 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(node.received(), vec![first, second]);
        // Nonce Get, then the two encrypted frames.
        let sent = stick.sent();
        assert_eq!(sent.len(), 3);
        assert_eq!(&sent[0].1[..2], &[0x9F, 0x01]);
        ctrl.close().await;
        while events.recv().await.is_some() {}
    }
}
