//! A fake Dyson 455: an MQTT 3.1/3.1.1 broker on one loopback port that behaves like the device
//! (Phase 2 plan section 5.5). It shares `lar_mqtt::packet` for framing and nothing else with the
//! plugin, so a misreading of the protocol in the plugin shows up as a failing test (card MD).

mod sim;

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use lar_mqtt::packet::{Decoder, Packet};
use lar_mqtt::{ConnectReturnCode, QoS};
use serde_json::Value;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{mpsc, watch};
use tokio::task::{JoinHandle, JoinSet};

use sim::{ClientEntry, Outbound, Sim};

/// A socket write that takes longer than this means the client has stopped reading.
const WRITE_TIMEOUT: Duration = Duration::from_secs(5);
/// MQTT 3.1 client ids are at most this long.
const MAX_ID_V31: usize = 23;

/// Which device to pretend to be.
#[derive(Clone, Debug)]
pub struct DeviceSpec {
    /// The serial; also the MQTT user name.
    pub serial: String,
    /// The MQTT password.
    pub credential: String,
    /// The product type, "455".
    pub product_type: String,
}

/// A running fake Dyson.
pub struct MockDyson {
    /// Where it listens.
    pub addr: SocketAddr,
    /// Inspect and steer the simulation.
    pub handle: Handle,
    task: JoinHandle<()>,
    cancel: watch::Sender<bool>,
}

fn lock(sim: &Mutex<Sim>) -> MutexGuard<'_, Sim> {
    // The simulation holds plain data, so a panic elsewhere leaves it usable.
    sim.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Starts a fake Dyson listening on `listen` (port 0 picks a free one).
pub async fn start(listen: SocketAddr, spec: DeviceSpec) -> std::io::Result<MockDyson> {
    let listener = TcpListener::bind(listen).await?;
    let addr = listener.local_addr()?;
    let sim = Arc::new(Mutex::new(Sim::new(spec)));
    let (cancel, cancel_rx) = watch::channel(false);
    let task = tokio::spawn(accept_loop(listener, Arc::clone(&sim), cancel_rx));
    Ok(MockDyson {
        addr,
        handle: Handle(sim),
        task,
        cancel,
    })
}

impl MockDyson {
    /// Closes every client and frees the port.
    pub async fn stop(self) {
        let _ = self.cancel.send(true);
        // The accept loop aborts every client task before it returns, which drops their sockets.
        let _ = self.task.await;
    }
}

async fn accept_loop(
    listener: TcpListener,
    sim: Arc<Mutex<Sim>>,
    mut cancel: watch::Receiver<bool>,
) {
    let mut clients = JoinSet::new();
    loop {
        tokio::select! {
            _ = cancel.changed() => break,
            Some(_) = clients.join_next(), if !clients.is_empty() => {}
            accepted = listener.accept() => match accepted {
                Ok((stream, _)) => {
                    clients.spawn(serve(stream, Arc::clone(&sim), cancel.clone()));
                }
                Err(e) => tracing::debug!("mock-dyson accept failed: {e}"),
            },
        }
    }
    drop(listener);
    clients.shutdown().await;
}

/// Whether `Flow::Stop` ends this connection.
enum Flow {
    Continue,
    Stop,
}

async fn write_packet(stream: &mut TcpStream, sim: &Mutex<Sim>, packet: &Packet) -> bool {
    if lock(sim).silent {
        return true;
    }
    let mut bytes = Vec::new();
    if packet.encode(&mut bytes).is_err() {
        return true;
    }
    matches!(
        tokio::time::timeout(WRITE_TIMEOUT, stream.write_all(&bytes)).await,
        Ok(Ok(()))
    )
}

/// One client connection, from accept to close.
async fn serve(mut stream: TcpStream, sim: Arc<Mutex<Sim>>, mut cancel: watch::Receiver<bool>) {
    let (tx, mut rx) = mpsc::unbounded_channel::<Outbound>();
    let mut decoder = Decoder::new(256 * 1024);
    let mut id: Option<u64> = None;
    let mut buf = [0u8; 4096];
    'conn: loop {
        tokio::select! {
            _ = cancel.changed() => break,
            out = rx.recv() => match out {
                Some(Outbound::Packet(p)) => {
                    if !write_packet(&mut stream, &sim, &p).await { break; }
                }
                Some(Outbound::Close) | None => break,
            },
            n = stream.read(&mut buf) => {
                let n = match n { Ok(0) | Err(_) => break, Ok(n) => n };
                let Ok(packets) = decoder.feed(&buf[..n]) else { break };
                for packet in packets {
                    match handle(&mut stream, &sim, &tx, &mut id, packet).await {
                        Flow::Continue => {}
                        Flow::Stop => break 'conn,
                    }
                }
            },
        }
    }
    if let Some(id) = id {
        lock(&sim).clients.retain(|c| c.id != id);
    }
}

/// The CONNACK code for a CONNECT, registering the client when it is accepted.
fn admit(
    sim: &Mutex<Sim>,
    tx: &mpsc::UnboundedSender<Outbound>,
    c: &lar_mqtt::packet::Connect,
) -> (ConnectReturnCode, Option<u64>) {
    let mut s = lock(sim);
    if !s.protocols.contains(&c.protocol.level()) {
        return (ConnectReturnCode::UnacceptableProtocol, None);
    }
    if c.protocol.level() == 3 && c.client_id.chars().count() > MAX_ID_V31 {
        return (ConnectReturnCode::IdentifierRejected, None);
    }
    let user_ok = c.username.as_deref() == Some(s.spec.serial.as_str());
    let pass_ok = c.password.as_deref() == Some(s.spec.credential.as_bytes());
    if !(user_ok && pass_ok) {
        return (ConnectReturnCode::BadCredentials, None);
    }
    if let Some(max) = s.max_clients {
        if s.kick_oldest {
            while s.clients.len() >= max && !s.clients.is_empty() {
                // `clients` is in connection order, so index 0 is the oldest.
                let oldest = s.clients.remove(0);
                let _ = oldest.tx.send(Outbound::Close);
            }
        } else if s.clients.len() >= max {
            return (ConnectReturnCode::ServerUnavailable, None);
        }
    }
    s.next_id += 1;
    let id = s.next_id;
    s.clients.push(ClientEntry {
        id,
        tx: tx.clone(),
        subscribed: false,
    });
    (ConnectReturnCode::Accepted, Some(id))
}

async fn handle(
    stream: &mut TcpStream,
    sim: &Arc<Mutex<Sim>>,
    tx: &mpsc::UnboundedSender<Outbound>,
    id: &mut Option<u64>,
    packet: Packet,
) -> Flow {
    // Nothing is allowed before CONNECT, and CONNECT only once.
    let Some(my_id) = *id else {
        let Packet::Connect(c) = packet else {
            return Flow::Stop;
        };
        let (code, new_id) = admit(sim, tx, &c);
        *id = new_id;
        let ack = Packet::ConnAck {
            session_present: false,
            code,
        };
        let sent = write_packet(stream, sim, &ack).await;
        return if sent && new_id.is_some() {
            Flow::Continue
        } else {
            Flow::Stop
        };
    };
    match packet {
        Packet::PingReq => reply(stream, sim, Packet::PingResp).await,
        Packet::Disconnect => Flow::Stop,
        Packet::Subscribe { pkid, topics } => {
            let granted = {
                let mut s = lock(sim);
                let topic = s.status_topic();
                let granted: Vec<Option<QoS>> = topics
                    .iter()
                    .map(|(filter, _)| (*filter == topic).then_some(QoS::AtMostOnce))
                    .collect();
                if granted.iter().any(Option::is_some)
                    && let Some(c) = s.clients.iter_mut().find(|c| c.id == my_id)
                {
                    c.subscribed = true;
                }
                granted
            };
            reply(stream, sim, Packet::SubAck { pkid, granted }).await
        }
        Packet::Unsubscribe { pkid, topics } => {
            {
                let mut s = lock(sim);
                let topic = s.status_topic();
                if topics.contains(&topic)
                    && let Some(c) = s.clients.iter_mut().find(|c| c.id == my_id)
                {
                    c.subscribed = false;
                }
            }
            reply(stream, sim, Packet::UnsubAck { pkid }).await
        }
        Packet::Publish(p) => {
            if p.qos == QoS::AtLeastOnce
                && let Some(pkid) = p.pkid
                && matches!(
                    reply(stream, sim, Packet::PubAck { pkid }).await,
                    Flow::Stop
                )
            {
                return Flow::Stop;
            }
            on_publish(sim, &p.topic, &p.payload);
            Flow::Continue
        }
        // Acks and anything else need no answer from a device.
        _ => Flow::Continue,
    }
}

async fn reply(stream: &mut TcpStream, sim: &Mutex<Sim>, packet: Packet) -> Flow {
    if write_packet(stream, sim, &packet).await {
        Flow::Continue
    } else {
        Flow::Stop
    }
}

/// A message on some topic: only the command topic matters.
fn on_publish(sim: &Arc<Mutex<Sim>>, topic: &str, payload: &[u8]) {
    let mut s = lock(sim);
    if topic != s.command_topic() {
        return;
    }
    let Ok(msg) = serde_json::from_slice::<Value>(payload) else {
        return;
    };
    s.commands.push(msg.clone());
    match msg.get("msg").and_then(Value::as_str) {
        Some("STATE-SET") => {
            if s.ignore_state_set {
                return;
            }
            let changes: Vec<(String, String)> = msg
                .get("data")
                .and_then(Value::as_object)
                .map(|o| {
                    o.iter()
                        .map(|(k, v)| {
                            let v = v.as_str().map_or_else(|| v.to_string(), str::to_string);
                            (k.clone(), v)
                        })
                        .collect()
                })
                .unwrap_or_default();
            let delay = s.apply_delay;
            let sim = Arc::clone(sim);
            // Detached on purpose: it only touches the shared state, and ends within `delay`.
            tokio::spawn(async move {
                tokio::time::sleep(delay).await;
                lock(&sim).apply(&changes, true);
            });
        }
        Some(other) => s.answer_request(other),
        None => {}
    }
}

/// A handle on the simulation, cheap to clone.
#[derive(Clone)]
pub struct Handle(Arc<Mutex<Sim>>);

impl Handle {
    /// The product-state fields now.
    pub fn product(&self) -> BTreeMap<String, String> {
        lock(&self.0).product.clone()
    }

    /// Changes a product field and sends STATE-CHANGE to subscribers.
    pub fn set_product(&self, key: &str, value: &str) {
        lock(&self.0).apply(&[(key.to_string(), value.to_string())], true);
    }

    /// Changes an environment field; seen on the next environment request.
    pub fn set_env(&self, key: &str, value: &str) {
        lock(&self.0).set_env(key, value);
    }

    /// Every JSON message received on the command topic, in order.
    pub fn commands(&self) -> Vec<serde_json::Value> {
        lock(&self.0).commands.clone()
    }

    /// How many clients are connected now.
    pub fn connections(&self) -> usize {
        lock(&self.0).clients.len()
    }

    /// Accept STATE-SET (PUBACK) but change nothing.
    pub fn ignore_state_set(&self, on: bool) {
        lock(&self.0).ignore_state_set = on;
    }

    /// Answer nothing at all, PINGREQ included.
    pub fn go_silent(&self, on: bool) {
        lock(&self.0).silent = on;
    }

    /// Close every client socket now.
    pub fn drop_clients(&self) {
        lock(&self.0).drop_clients();
    }

    /// The MQTT protocol levels CONNECT may use; default `[3, 4]`.
    pub fn set_protocols(&self, levels: &[u8]) {
        lock(&self.0).protocols = levels.to_vec();
    }

    /// Limit simultaneous clients; over the limit gets CONNACK 3, or with `kick_oldest` the oldest is dropped.
    pub fn set_max_clients(&self, max: Option<usize>, kick_oldest: bool) {
        let mut s = lock(&self.0);
        s.max_clients = max;
        s.kick_oldest = kick_oldest;
    }

    /// How long a STATE-SET takes to apply; default 200 ms.
    pub fn set_apply_delay(&self, d: Duration) {
        lock(&self.0).apply_delay = d;
    }
}
