//! The MQTT client: one connection, driven by a spawned task.
//!
//! The driver task owns the socket. Everything else talks to it over channels, so nothing here
//! holds a lock across an await and the task never blocks the single-threaded runtime.

use std::collections::{HashMap, VecDeque};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::net::tcp::{OwnedReadHalf, OwnedWriteHalf};
use tokio::sync::{mpsc, oneshot};
use tokio::time::{Instant, sleep_until, timeout};
use tracing::debug;

use crate::packet::{Connect, Decoder, Packet, Publish};
use crate::{ConnectOptions, ConnectReturnCode, Message, MqttError, QoS};

const COMMAND_CAPACITY: usize = 16;
const EVENT_CAPACITY: usize = 64;
const READ_BUFFER: usize = 8 * 1024;
/// How long the driver waits for a slow consumer of `Events` before it drops a message.
const EVENT_SEND_LIMIT: Duration = Duration::from_secs(1);

type PublishReply = oneshot::Sender<Result<(), MqttError>>;
type SubscribeReply = oneshot::Sender<Result<Option<QoS>, MqttError>>;

enum Command {
    Subscribe {
        topic: String,
        qos: QoS,
        reply: SubscribeReply,
    },
    Publish {
        topic: String,
        payload: Vec<u8>,
        qos: QoS,
        retain: bool,
        reply: PublishReply,
    },
    Disconnect {
        done: oneshot::Sender<()>,
    },
}

/// Connects, sends CONNECT (clean session), waits for CONNACK, then spawns the connection's driver task.
pub async fn connect(opts: ConnectOptions) -> Result<(Client, Events), MqttError> {
    let handshake = timeout(opts.connect_timeout, handshake(&opts)).await;
    let (stream, decoder, leftover) = match handshake {
        Ok(result) => result?,
        Err(_) => return Err(MqttError::Timeout("CONNACK")),
    };
    debug!(host = %opts.host, port = opts.port, "mqtt connected");

    let (cmd_tx, cmd_rx) = mpsc::channel(COMMAND_CAPACITY);
    let (event_tx, event_rx) = mpsc::channel(EVENT_CAPACITY);
    let closed = Arc::new(AtomicBool::new(false));
    let (reader, writer) = stream.into_split();
    let driver = Driver {
        reader,
        writer,
        decoder,
        cmd_rx,
        event_tx,
        closed: closed.clone(),
        keep_alive: opts.keep_alive,
        ack_timeout: opts.ack_timeout,
        pending: HashMap::new(),
        next_id: 0,
        last_sent: Instant::now(),
        ping_deadline: None,
    };
    tokio::spawn(driver.run(leftover));
    Ok((
        Client { tx: cmd_tx, closed },
        Events {
            rx: event_rx,
            ended: false,
        },
    ))
}

/// TCP connect, CONNECT, CONNACK. Packets that arrive in the same read as the CONNACK are kept.
async fn handshake(
    opts: &ConnectOptions,
) -> Result<(TcpStream, Decoder, VecDeque<Packet>), MqttError> {
    let mut stream = TcpStream::connect((opts.host.as_str(), opts.port))
        .await
        .map_err(io_err)?;
    stream.set_nodelay(true).map_err(io_err)?;

    let connect = Packet::Connect(Connect {
        protocol: opts.protocol,
        client_id: opts.client_id.clone(),
        clean_session: true,
        keep_alive_secs: u16::try_from(opts.keep_alive.as_secs()).unwrap_or(u16::MAX),
        username: opts.username.clone(),
        password: opts
            .password
            .as_ref()
            .map(|p| p.expose().as_bytes().to_vec()),
    });
    let mut out = Vec::new();
    connect.encode(&mut out)?;
    stream.write_all(&out).await.map_err(io_err)?;

    let mut decoder = Decoder::new(opts.max_packet);
    let mut buf = vec![0u8; READ_BUFFER];
    loop {
        let n = stream.read(&mut buf).await.map_err(io_err)?;
        if n == 0 {
            return Err(MqttError::Closed);
        }
        let mut packets: VecDeque<Packet> = decoder.feed(&buf[..n])?.into();
        let Some(first) = packets.pop_front() else {
            continue;
        };
        return match first {
            Packet::ConnAck {
                code: ConnectReturnCode::Accepted,
                ..
            } => Ok((stream, decoder, packets)),
            Packet::ConnAck { code, .. } => Err(MqttError::Refused(code)),
            other => Err(MqttError::Protocol(format!(
                "expected CONNACK, got {}",
                kind(&other)
            ))),
        };
    }
}

fn io_err(e: std::io::Error) -> MqttError {
    MqttError::Io(e.to_string())
}

/// A packet's name for error messages (never its contents, which might hold secrets).
fn kind(p: &Packet) -> &'static str {
    match p {
        Packet::Connect(_) => "CONNECT",
        Packet::ConnAck { .. } => "CONNACK",
        Packet::Publish(_) => "PUBLISH",
        Packet::PubAck { .. } => "PUBACK",
        Packet::Subscribe { .. } => "SUBSCRIBE",
        Packet::SubAck { .. } => "SUBACK",
        Packet::Unsubscribe { .. } => "UNSUBSCRIBE",
        Packet::UnsubAck { .. } => "UNSUBACK",
        Packet::PingReq => "PINGREQ",
        Packet::PingResp => "PINGRESP",
        Packet::Disconnect => "DISCONNECT",
    }
}

/// Cheap to clone. Every method fails with `Closed` once the connection is gone.
#[derive(Clone)]
pub struct Client {
    tx: mpsc::Sender<Command>,
    closed: Arc<AtomicBool>,
}

impl Client {
    async fn send(&self, cmd: Command) -> Result<(), MqttError> {
        if self.is_closed() {
            return Err(MqttError::Closed);
        }
        self.tx.send(cmd).await.map_err(|_| MqttError::Closed)
    }

    /// Subscribes and waits for SUBACK; `None` means the broker refused.
    pub async fn subscribe(&self, topic: &str, qos: QoS) -> Result<Option<QoS>, MqttError> {
        let (reply, rx) = oneshot::channel();
        self.send(Command::Subscribe {
            topic: topic.to_owned(),
            qos,
            reply,
        })
        .await?;
        rx.await.map_err(|_| MqttError::Closed)?
    }

    /// Publishes; QoS 1 waits for PUBACK.
    pub async fn publish(
        &self,
        topic: &str,
        payload: Vec<u8>,
        qos: QoS,
        retain: bool,
    ) -> Result<(), MqttError> {
        let (reply, rx) = oneshot::channel();
        self.send(Command::Publish {
            topic: topic.to_owned(),
            payload,
            qos,
            retain,
            reply,
        })
        .await?;
        rx.await.map_err(|_| MqttError::Closed)?
    }

    /// Sends DISCONNECT and closes; never fails.
    pub async fn disconnect(&self) {
        let (done, rx) = oneshot::channel();
        if self.send(Command::Disconnect { done }).await.is_ok() {
            // The driver's write is bounded by `ack_timeout`, so this wait is too.
            let _ = rx.await;
        }
    }

    /// Whether the connection has ended.
    pub fn is_closed(&self) -> bool {
        self.closed.load(Ordering::Acquire) || self.tx.is_closed()
    }
}

/// Incoming messages. Yields the error that ended the connection once, then `Closed` forever.
pub struct Events {
    rx: mpsc::Receiver<Result<Message, MqttError>>,
    ended: bool,
}

impl Events {
    /// The next message, or the error that ended the connection.
    pub async fn recv(&mut self) -> Result<Message, MqttError> {
        if self.ended {
            return Err(MqttError::Closed);
        }
        match self.rx.recv().await {
            Some(Ok(m)) => Ok(m),
            Some(Err(e)) => {
                self.ended = true;
                Err(e)
            }
            None => {
                self.ended = true;
                Err(MqttError::Closed)
            }
        }
    }
}

/// A call waiting for its acknowledgement.
enum Waiting {
    Publish(PublishReply),
    Subscribe(SubscribeReply),
}

struct Pending {
    deadline: Instant,
    what: &'static str,
    waiting: Waiting,
}

impl Pending {
    fn fail(self, e: MqttError) {
        match self.waiting {
            Waiting::Publish(r) => {
                let _ = r.send(Err(e));
            }
            Waiting::Subscribe(r) => {
                let _ = r.send(Err(e));
            }
        }
    }
}

struct Driver {
    reader: OwnedReadHalf,
    writer: OwnedWriteHalf,
    decoder: Decoder,
    cmd_rx: mpsc::Receiver<Command>,
    event_tx: mpsc::Sender<Result<Message, MqttError>>,
    closed: Arc<AtomicBool>,
    keep_alive: Duration,
    ack_timeout: Duration,
    pending: HashMap<u16, Pending>,
    next_id: u16,
    last_sent: Instant,
    ping_deadline: Option<Instant>,
}

impl Driver {
    /// Runs until the connection ends, then tells everyone why.
    async fn run(mut self, leftover: VecDeque<Packet>) {
        let result = self.drive(leftover).await;
        // Order matters: callers must see `Closed` as soon as they are woken.
        self.closed.store(true, Ordering::Release);
        self.cmd_rx.close();
        let end = result.err();
        match &end {
            Some(e) => debug!(error = %e, "mqtt connection ended"),
            None => debug!("mqtt connection closed locally"),
        }
        let err = end.clone().unwrap_or(MqttError::Closed);
        for (_, p) in self.pending.drain() {
            p.fail(err.clone());
        }
        while let Ok(cmd) = self.cmd_rx.try_recv() {
            match cmd {
                Command::Subscribe { reply, .. } => {
                    let _ = reply.send(Err(err.clone()));
                }
                Command::Publish { reply, .. } => {
                    let _ = reply.send(Err(err.clone()));
                }
                Command::Disconnect { done } => {
                    let _ = done.send(());
                }
            }
        }
        if let Some(e) = end {
            let _ = timeout(EVENT_SEND_LIMIT, self.event_tx.send(Err(e))).await;
        }
        let _ = self.writer.shutdown().await;
    }

    /// `Ok(())` is a clean local end; an `Err` is what ended the connection.
    async fn drive(&mut self, leftover: VecDeque<Packet>) -> Result<(), MqttError> {
        for packet in leftover {
            self.on_packet(packet).await?;
        }
        let mut buf = vec![0u8; READ_BUFFER];
        loop {
            let deadline = self.next_deadline();
            tokio::select! {
                read = self.reader.read(&mut buf) => {
                    let n = read.map_err(io_err)?;
                    if n == 0 {
                        return Err(MqttError::Closed);
                    }
                    for packet in self.decoder.feed(&buf[..n])? {
                        self.on_packet(packet).await?;
                    }
                }
                cmd = self.cmd_rx.recv() => match cmd {
                    Some(Command::Disconnect { done }) => {
                        let _ = self.write(&Packet::Disconnect).await;
                        let _ = done.send(());
                        return Ok(());
                    }
                    Some(cmd) => self.on_command(cmd).await?,
                    None => {
                        // Every Client is gone.
                        let _ = self.write(&Packet::Disconnect).await;
                        return Ok(());
                    }
                },
                () = sleep_until(deadline) => self.on_timer().await?,
            }
        }
    }

    /// The earliest of the ack deadlines, the ping deadline and the next keep-alive ping.
    fn next_deadline(&self) -> Instant {
        let mut next = Instant::now() + Duration::from_secs(3600);
        for p in self.pending.values() {
            next = next.min(p.deadline);
        }
        match self.ping_deadline {
            Some(d) => next = next.min(d),
            None if !self.keep_alive.is_zero() => next = next.min(self.last_sent + self.keep_alive),
            None => {}
        }
        next
    }

    async fn on_timer(&mut self) -> Result<(), MqttError> {
        let now = Instant::now();
        let missed = self
            .pending
            .values()
            .filter(|p| p.deadline <= now)
            .min_by_key(|p| p.deadline)
            .map(|p| p.what);
        if let Some(what) = missed {
            return Err(MqttError::Timeout(what));
        }
        match self.ping_deadline {
            Some(d) if d <= now => return Err(MqttError::Timeout("PINGRESP")),
            Some(_) => {}
            None => {
                if !self.keep_alive.is_zero() && self.last_sent + self.keep_alive <= now {
                    self.write(&Packet::PingReq).await?;
                    self.ping_deadline = Some(Instant::now() + self.ack_timeout);
                }
            }
        }
        Ok(())
    }

    async fn write(&mut self, packet: &Packet) -> Result<(), MqttError> {
        let mut out = Vec::new();
        packet.encode(&mut out)?;
        match timeout(self.ack_timeout, self.writer.write_all(&out)).await {
            Err(_) => Err(MqttError::Timeout("write")),
            Ok(Err(e)) => Err(io_err(e)),
            Ok(Ok(())) => {
                self.last_sent = Instant::now();
                Ok(())
            }
        }
    }

    /// The next free packet id, 1 to 65535, wrapping and skipping ids in use.
    fn alloc_id(&mut self) -> Result<u16, MqttError> {
        for _ in 0..=u16::MAX {
            self.next_id = if self.next_id == u16::MAX {
                1
            } else {
                self.next_id + 1
            };
            if !self.pending.contains_key(&self.next_id) {
                return Ok(self.next_id);
            }
        }
        Err(MqttError::Protocol("no free packet id".to_owned()))
    }

    async fn on_command(&mut self, cmd: Command) -> Result<(), MqttError> {
        match cmd {
            Command::Disconnect { done } => {
                // Handled in `drive`; kept total so the match is exhaustive.
                let _ = done.send(());
                Ok(())
            }
            Command::Subscribe { topic, qos, reply } => {
                let pkid = match self.alloc_id() {
                    Ok(id) => id,
                    Err(e) => {
                        let _ = reply.send(Err(e));
                        return Ok(());
                    }
                };
                let packet = Packet::Subscribe {
                    pkid,
                    topics: vec![(topic, qos)],
                };
                if let Err(e) = self.write(&packet).await {
                    let _ = reply.send(Err(e.clone()));
                    return Err(e);
                }
                self.pending.insert(
                    pkid,
                    Pending {
                        deadline: Instant::now() + self.ack_timeout,
                        what: "SUBACK",
                        waiting: Waiting::Subscribe(reply),
                    },
                );
                Ok(())
            }
            Command::Publish {
                topic,
                payload,
                qos,
                retain,
                reply,
            } => {
                let pkid = match qos {
                    QoS::AtMostOnce => None,
                    QoS::AtLeastOnce => match self.alloc_id() {
                        Ok(id) => Some(id),
                        Err(e) => {
                            let _ = reply.send(Err(e));
                            return Ok(());
                        }
                    },
                };
                let packet = Packet::Publish(Publish {
                    dup: false,
                    qos,
                    retain,
                    topic,
                    pkid,
                    payload,
                });
                // An unencodable packet (say, an oversized topic) fails only this call.
                let mut probe = Vec::new();
                if let Err(e) = packet.encode(&mut probe) {
                    let _ = reply.send(Err(e));
                    return Ok(());
                }
                if let Err(e) = self.write(&packet).await {
                    let _ = reply.send(Err(e.clone()));
                    return Err(e);
                }
                match pkid {
                    None => {
                        let _ = reply.send(Ok(()));
                    }
                    Some(id) => {
                        self.pending.insert(
                            id,
                            Pending {
                                deadline: Instant::now() + self.ack_timeout,
                                what: "PUBACK",
                                waiting: Waiting::Publish(reply),
                            },
                        );
                    }
                }
                Ok(())
            }
        }
    }

    async fn on_packet(&mut self, packet: Packet) -> Result<(), MqttError> {
        match packet {
            Packet::Publish(p) => {
                if p.qos == QoS::AtLeastOnce {
                    let pkid = p
                        .pkid
                        .ok_or_else(|| MqttError::Protocol("QoS 1 PUBLISH without id".into()))?;
                    self.write(&Packet::PubAck { pkid }).await?;
                }
                let msg = Message {
                    topic: p.topic,
                    payload: p.payload,
                    qos: p.qos,
                    retain: p.retain,
                };
                if self.event_tx.is_closed() {
                    debug!(topic = %msg.topic, "mqtt message dropped: nobody is listening");
                } else if timeout(EVENT_SEND_LIMIT, self.event_tx.send(Ok(msg)))
                    .await
                    .is_err()
                {
                    debug!("mqtt message dropped: the consumer is too slow");
                }
                Ok(())
            }
            Packet::PubAck { pkid } => {
                match self.pending.remove(&pkid) {
                    Some(Pending {
                        waiting: Waiting::Publish(r),
                        ..
                    }) => {
                        let _ = r.send(Ok(()));
                    }
                    Some(other) => {
                        other.fail(MqttError::Protocol("PUBACK for a SUBSCRIBE".into()));
                        return Err(MqttError::Protocol("PUBACK for a SUBSCRIBE".into()));
                    }
                    None => debug!(pkid, "mqtt PUBACK with no waiting publish"),
                }
                Ok(())
            }
            Packet::SubAck { pkid, granted } => {
                match self.pending.remove(&pkid) {
                    Some(Pending {
                        waiting: Waiting::Subscribe(r),
                        ..
                    }) => match granted.first() {
                        Some(g) => {
                            let _ = r.send(Ok(*g));
                        }
                        None => {
                            let e = MqttError::Protocol("empty SUBACK".into());
                            let _ = r.send(Err(e.clone()));
                            return Err(e);
                        }
                    },
                    Some(other) => {
                        other.fail(MqttError::Protocol("SUBACK for a PUBLISH".into()));
                        return Err(MqttError::Protocol("SUBACK for a PUBLISH".into()));
                    }
                    None => debug!(pkid, "mqtt SUBACK with no waiting subscribe"),
                }
                Ok(())
            }
            // Lar never sends UNSUBSCRIBE, so an UNSUBACK is unexpected.
            Packet::PingResp => {
                self.ping_deadline = None;
                Ok(())
            }
            other => Err(MqttError::Protocol(format!(
                "unexpected {} from the broker",
                kind(&other)
            ))),
        }
    }
}
