//! A fake Z-Wave USB stick for Lar's tests and CI.
//!
//! It has its own frame encoder and does not depend on `lar-zwave`, so the driver is checked
//! against code written separately. It never encrypts: tests that need S2 traffic use
//! `SimNode` from `lar-zwave`.

mod pty;
mod stick;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use tokio::sync::{Notify, mpsc, oneshot};

use stick::Cmd;

/// What the fake stick is like.
#[derive(Clone, Debug)]
pub struct MockConfig {
    /// The home id.
    pub home_id: u32,
    /// The controller's own node id.
    pub own_node: u8,
    /// The library text, such as "Z-Wave 7.21".
    pub library: String,
    /// Chip type and version.
    pub chip: (u8, u8),
    /// The nodes the stick already knows.
    pub nodes: Vec<MockNode>,
    /// The NVM image `NVM Backup/Restore` reads.
    pub nvm: Vec<u8>,
    /// Whether Serial API Setup lists the node id size command.
    pub supports_node_id_setup: bool,
    /// Whether the stick answers the extended NVM function 0x3D (32-bit offsets) and lists it
    /// in its capabilities.
    pub supports_nvm_ext: bool,
}

/// A node in the fake stick's memory.
#[derive(Clone, Debug)]
pub struct MockNode {
    /// The node id.
    pub id: u8,
    /// The node listens all the time.
    pub listening: bool,
    /// Generic device class.
    pub generic: u8,
    /// Specific device class.
    pub specific: u8,
    /// The command classes in its node information frame.
    pub nif: Vec<u8>,
}

/// A fault to inject into the next exchange.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Fault {
    /// Do not ACK the next host frame.
    DropNextAck,
    /// Answer the next host frame with NAK.
    NakNext,
    /// Answer the next host frame with CAN.
    CanNext,
    /// Send the next frame with a wrong checksum.
    CorruptNextChecksum,
    /// Answer the next SendData with "not accepted".
    RejectNextSendData,
    /// Answer the next SendData callback with a failure.
    FailNextSendDataCallback,
    /// Wait this long before the next response.
    SlowNextResponse(Duration),
}

/// Answers SendData to a node: returns the frames that node sends back.
pub type Responder = Box<dyn FnMut(u8, &[u8]) -> Vec<Vec<u8>> + Send>;

/// What the fake stick remembers. Never locked across an `.await`.
pub(crate) struct State {
    pub(crate) config: MockConfig,
    pub(crate) own_node: u8,
    pub(crate) nodes: Vec<MockNode>,
    pub(crate) responders: HashMap<u8, Responder>,
    pub(crate) sent: Vec<(u8, Vec<u8>)>,
    pub(crate) functions: Vec<u8>,
    /// Starts off, so a test can see the driver turn the radio on.
    pub(crate) rf_on: bool,
    pub(crate) id_bits: u8,
    pub(crate) faults: Vec<Fault>,
    pub(crate) arm_join: Option<MockNode>,
    pub(crate) arm_leave: Option<u8>,
}

/// The fake stick's shared state and its channel to the engine.
pub(crate) struct Inner {
    tx: mpsc::UnboundedSender<Cmd>,
    state: Mutex<State>,
    sent_changed: Notify,
}

impl Inner {
    pub(crate) fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Removes and returns the first fault `pick` accepts.
    pub(crate) fn take_fault(&self, pick: impl Fn(&Fault) -> bool) -> Option<Fault> {
        let mut s = self.state();
        let at = s.faults.iter().position(pick)?;
        Some(s.faults.remove(at))
    }

    pub(crate) fn record_function(&self, func: u8) {
        self.state().functions.push(func);
    }

    pub(crate) fn record_sent(&self, node: u8, data: Vec<u8>) {
        self.state().sent.push((node, data));
        self.sent_changed.notify_waiters();
    }

    /// Calls the node's responder. It runs outside the lock, so it may call back into the stick.
    pub(crate) fn run_responder(&self, node: u8, data: &[u8]) -> Vec<Vec<u8>> {
        let Some(mut responder) = self.state().responders.remove(&node) else {
            return Vec::new();
        };
        let replies = responder(node, data);
        self.state().responders.entry(node).or_insert(responder);
        replies
    }
}

/// The fake stick. Cheap to clone.
#[derive(Clone)]
pub struct MockStick {
    inner: Arc<Inner>,
}

impl MockStick {
    /// Starts the engine on `io`. Needs a running tokio runtime.
    fn start<IO>(cfg: MockConfig, io: IO) -> MockStick
    where
        IO: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
    {
        let (tx, rx) = mpsc::unbounded_channel();
        let inner = Arc::new(Inner {
            tx,
            state: Mutex::new(State {
                own_node: cfg.own_node,
                nodes: cfg.nodes.clone(),
                config: cfg,
                responders: HashMap::new(),
                sent: Vec::new(),
                functions: Vec::new(),
                rf_on: false,
                id_bits: 16,
                faults: Vec::new(),
                arm_join: None,
                arm_leave: None,
            }),
            sent_changed: Notify::new(),
        });
        tokio::spawn(stick::run(io, Arc::clone(&inner), rx));
        MockStick { inner }
    }

    /// Starts a fake stick on an in-memory stream.
    pub fn spawn(cfg: MockConfig) -> (MockStick, tokio::io::DuplexStream) {
        let (host, stick_end) = tokio::io::duplex(64 * 1024);
        (MockStick::start(cfg, stick_end), host)
    }

    /// Starts a fake stick on a pseudo-terminal; returns the path of its follower side.
    pub fn spawn_pty(cfg: MockConfig) -> anyhow::Result<(MockStick, PathBuf)> {
        let (master, path) = pty::open()?;
        Ok((MockStick::start(cfg, master), path))
    }

    async fn deliver(&self, from: u8, payload: &[u8], bridge: bool) {
        let (done, wait) = oneshot::channel();
        let cmd = Cmd::Inject {
            from,
            payload: payload.to_vec(),
            bridge,
            done,
        };
        if self.inner.tx.send(cmd).is_ok() {
            // Returns when the host ACKed, we gave up, or the stick was closed.
            let _ = wait.await;
        }
    }

    /// A node sends `payload` to the controller (function 0x04).
    pub async fn inject(&self, from: u8, payload: &[u8]) {
        self.deliver(from, payload, false).await;
    }

    /// A node sends `payload` to the controller as function 0xA8.
    pub async fn inject_bridge(&self, from: u8, payload: &[u8]) {
        self.deliver(from, payload, true).await;
    }

    /// Sets how SendData to `node` is answered.
    pub fn set_responder(&self, node: u8, responder: Responder) {
        self.inner.state().responders.insert(node, responder);
    }

    /// The next AddNode(any) finds this node.
    pub fn arm_join(&self, node: MockNode) {
        self.inner.state().arm_join = Some(node);
        let _ = self.inner.tx.send(Cmd::Wake);
    }

    /// The next RemoveNode(any) removes `id`.
    pub fn arm_leave(&self, id: u8) {
        self.inner.state().arm_leave = Some(id);
        let _ = self.inner.tx.send(Cmd::Wake);
    }

    /// SendData payloads, in order.
    pub fn sent(&self) -> Vec<(u8, Vec<u8>)> {
        self.inner.state().sent.clone()
    }

    /// Waits until `count` SendData payloads were seen, or `timeout` passes; returns them.
    pub async fn wait_sent(&self, count: usize, timeout: Duration) -> Vec<(u8, Vec<u8>)> {
        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            let changed = self.inner.sent_changed.notified();
            tokio::pin!(changed);
            // Registered before the check, so a SendData in between is not missed.
            changed.as_mut().enable();
            let sent = self.sent();
            if sent.len() >= count {
                return sent;
            }
            if tokio::time::timeout_at(deadline, changed).await.is_err() {
                return self.sent();
            }
        }
    }

    /// Every function id the host sent, in order. Frames the stick refused (a fault) don't count.
    pub fn functions(&self) -> Vec<u8> {
        self.inner.state().functions.clone()
    }

    /// Whether the radio is on. It starts off, so a test can see the driver turn it on.
    pub fn rf_on(&self) -> bool {
        self.inner.state().rf_on
    }

    /// The node id size in bits; starts at 16 to prove the driver sets 8.
    pub fn node_id_bits(&self) -> u8 {
        self.inner.state().id_bits
    }

    /// Injects a fault.
    pub fn fault(&self, fault: Fault) {
        self.inner.state().faults.push(fault);
    }

    /// Closes the stream, as if the stick were unplugged.
    pub fn close(&self) {
        let _ = self.inner.tx.send(Cmd::Close);
    }
}
