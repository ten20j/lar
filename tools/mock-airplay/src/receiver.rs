//! The mock's TCP side: the RTSP/HTTP connection (plain until pairing, then encrypted) and the
//! event channel. It plays the receiver's half of §2.2 of phase-6-plan.md.

use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use anyhow::{anyhow, bail};
use lar_airplay::consts::{
    BPLIST_TYPE, CONTROL_READ, CONTROL_SALT, CONTROL_WRITE, EVENTS_READ, EVENTS_SALT, EVENTS_WRITE,
    STREAM_TYPE_REALTIME,
};
use lar_airplay::plist::{self, Value};
use lar_airplay::rtsp::{Request, Response, parse_request, parse_response};
use lar_hap::SessionKey;
use lar_hap::cipher::FramedSession;
use lar_hap::kdf::{KeyPair, derive_pair};
use lar_hap::pairing::{TRANSIENT_PIN, TransientServer};
use lar_hap::tlv8::{Tlv8, tag};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{Notify, mpsc, oneshot};
use tokio::task::AbortHandle;

use crate::udp::{self, DropPlan};
use crate::{Fault, Inner, MockEvent, lock};

/// pyatv sends pair-setup bodies as `application/octet-stream` (`hap_transient.py`).
const PAIR_TYPE: &str = "application/octet-stream";

/// The speaker's features: the value a real HomePod mini reports (tests/fixtures of lar-airplay,
/// info_homepod_mini.md). Bits 38 (AirPlay 2) and 43 (transient pairing) are set.
const FEATURES: i64 = 0x3C35_6BD0_4A7F_CA00;
/// The same speaker's status flags (0x80404): no "pairing is required" bit (0x8 or 0x200).
const STATUS_FLAGS: i64 = 0x0008_0404;

/// How long the stream SETUP waits for the sender to answer a timing request. The first request
/// goes out at once, so a working sender answers within milliseconds.
const TIMING_WAIT: Duration = Duration::from_secs(3);

/// A request for the event channel task: send one request and say what status came back.
pub(crate) struct EventCmd {
    /// Where the answer's status goes.
    pub(crate) reply: oneshot::Sender<anyhow::Result<u16>>,
}

/// Accepts connections until the task is stopped.
pub(crate) async fn accept_loop(inner: Arc<Inner>, listener: TcpListener) {
    loop {
        match listener.accept().await {
            Ok((stream, peer)) => {
                inner.spawn(serve(inner.clone(), stream, peer));
            }
            Err(_) => tokio::time::sleep(Duration::from_millis(50)).await,
        }
    }
}

/// One TCP connection, from `Connected` until it closes.
async fn serve(inner: Arc<Inner>, mut stream: TcpStream, peer: SocketAddr) {
    // Small messages: don't let Nagle hold an answer back. A failure here is harmless.
    let _ = stream.set_nodelay(true);
    inner.record(MockEvent::Connected);
    let mut conn = Conn::new(inner, peer);
    // An error is a closed or broken connection; there is nobody to tell.
    let _ = conn.run(&mut stream).await;
    conn.stop_tasks();
}

/// What `handle` wants done after the request.
struct Out {
    /// The answer; None means stay silent.
    resp: Option<Response>,
    /// Pairing finished: encrypt everything from now on with keys from this.
    key: Option<SessionKey>,
}

impl Out {
    fn say(resp: Response) -> Self {
        Self {
            resp: Some(resp),
            key: None,
        }
    }

    fn silent() -> Self {
        Self {
            resp: None,
            key: None,
        }
    }
}

/// An answer that echoes the request's protocol and CSeq (pyatv `support/rtsp.py` matches by CSeq).
fn reply(req: &Request, status: u16, reason: &str) -> Response {
    let mut resp =
        Response::new(&req.protocol, status, reason).with_header("Server", "AirTunes/366.0");
    if let Some(cseq) = req.header("CSeq") {
        resp = resp.with_header("CSeq", cseq);
    }
    resp
}

fn ok(req: &Request) -> Response {
    reply(req, 200, "OK")
}

fn bad(req: &Request) -> Out {
    Out::say(reply(req, 400, "Bad Request"))
}

fn plist_reply(req: &Request, value: &Value) -> Out {
    Out::say(ok(req).with_body(BPLIST_TYPE, plist::to_bplist(value)))
}

/// Per-connection state.
struct Conn {
    inner: Arc<Inner>,
    peer: SocketAddr,
    /// Set once pair-setup succeeded: both directions are encrypted.
    framed: Option<FramedSession>,
    /// K from pair-setup, for the event channel's keys.
    key: Option<SessionKey>,
    /// Plain request bytes not yet parsed.
    rbuf: Vec<u8>,
    /// Between M1 and M3.
    server: Option<TransientServer>,
    /// How many M3s this connection has sent (WrongProofOnce hits the first).
    pairings: u32,
    /// True when this connection's stream is the first session of the mock.
    first_session: bool,
    /// Wakes `run` so it closes the connection (DropAfterPackets).
    drop_now: Arc<Notify>,
    /// The UDP and event tasks of this connection's stream.
    tasks: Vec<AbortHandle>,
}

impl Conn {
    fn new(inner: Arc<Inner>, peer: SocketAddr) -> Self {
        Self {
            inner,
            peer,
            framed: None,
            key: None,
            rbuf: Vec::new(),
            server: None,
            pairings: 0,
            first_session: false,
            drop_now: Arc::new(Notify::new()),
            tasks: Vec::new(),
        }
    }

    fn stop_tasks(&mut self) {
        for t in self.tasks.drain(..) {
            t.abort();
        }
    }

    /// Reads requests and answers them until the sender hangs up or a fault drops the connection.
    async fn run(&mut self, stream: &mut TcpStream) -> anyhow::Result<()> {
        let mut buf = vec![0u8; 8192];
        let drop_now = self.drop_now.clone();
        loop {
            let n = tokio::select! {
                read = stream.read(&mut buf) => read?,
                _ = drop_now.notified() => return Ok(()),
            };
            if n == 0 {
                return Ok(());
            }
            self.absorb(buf.get(..n).unwrap_or_default())?;
            while let Some((req, used)) =
                parse_request(&self.rbuf).map_err(|e| anyhow!("bad request: {e}"))?
            {
                self.rbuf.drain(..used);
                let out = self.handle(req).await;
                if let Some(resp) = out.resp {
                    if let Some(delay) = self.inner.fault(|f| match f {
                        Fault::SlowResponses(d) => Some(*d),
                        _ => None,
                    }) {
                        tokio::time::sleep(delay).await;
                    }
                    self.send(stream, &finish(resp).encode()).await?;
                }
                if let Some(key) = out.key {
                    self.encrypt_from_now(key)?;
                }
            }
        }
    }

    /// Adds received bytes to the plain buffer, decrypting them if the connection is paired.
    fn absorb(&mut self, bytes: &[u8]) -> anyhow::Result<()> {
        match self.framed.as_mut() {
            Some(framed) => {
                framed.push(bytes);
                let plain = framed
                    .open_available()
                    .map_err(|e| anyhow!("bad encrypted block: {e}"))?;
                self.rbuf.extend_from_slice(&plain);
            }
            None => self.rbuf.extend_from_slice(bytes),
        }
        Ok(())
    }

    /// Writes bytes, sealed if the connection is paired.
    async fn send(&mut self, stream: &mut TcpStream, bytes: &[u8]) -> anyhow::Result<()> {
        let wire = match self.framed.as_mut() {
            Some(framed) => framed.seal(bytes),
            None => bytes.to_vec(),
        };
        stream.write_all(&wire).await?;
        stream.flush().await?;
        Ok(())
    }

    /// §2.2 step 4. The mock mirrors the sender: it writes with the Control-Read key and reads with
    /// the Control-Write key.
    fn encrypt_from_now(&mut self, key: SessionKey) -> anyhow::Result<()> {
        let keys = derive_pair(&key, CONTROL_SALT, CONTROL_READ, CONTROL_WRITE);
        self.framed = Some(FramedSession::new(keys));
        self.key = Some(key);
        // Bytes that arrived behind the M3 are encrypted ones.
        let rest = std::mem::take(&mut self.rbuf);
        self.absorb(&rest)
    }

    async fn handle(&mut self, req: Request) -> Out {
        match (req.method.as_str(), req.uri.as_str()) {
            ("GET", "/info") => {
                self.inner.record(MockEvent::InfoServed {
                    encrypted: self.framed.is_some(),
                });
                plist_reply(&req, &self.info())
            }
            ("POST", "/pair-pin-start") => Out::say(ok(&req)),
            ("POST", "/pair-setup") => self.pair_setup(&req).await,
            ("POST", "/feedback") => {
                self.inner.record(MockEvent::Feedback);
                if self.inner.has_fault(|f| *f == Fault::SilentFeedback) {
                    Out::silent()
                } else {
                    Out::say(ok(&req))
                }
            }
            ("SETUP", _) => self.setup(&req).await,
            ("RECORD", _) => {
                self.inner.record(MockEvent::Record);
                Out::say(ok(&req).with_header("Audio-Latency", lar_airplay::consts::LATENCY_MIN))
            }
            ("FLUSH", _) => {
                let (seq, rtptime) = parse_rtp_info(req.header("RTP-Info").unwrap_or_default());
                self.inner.record(MockEvent::Flush { seq, rtptime });
                Out::say(ok(&req))
            }
            ("SET_PARAMETER", _) => self.set_parameter(&req),
            ("TEARDOWN", _) => {
                self.inner.record(MockEvent::Teardown);
                self.stop_tasks();
                Out::say(ok(&req))
            }
            ("OPTIONS", _) => Out::say(ok(&req).with_header(
                "Public",
                "SETUP, RECORD, FLUSH, TEARDOWN, SET_PARAMETER, GET, POST",
            )),
            _ => Out::say(reply(&req, 501, "Not Implemented")),
        }
    }

    /// The plist a HomePod gives to GET /info; the fields Lar reads, with real-looking values.
    fn info(&self) -> Value {
        Value::dict(vec![
            ("name", Value::String(self.inner.name.clone())),
            ("model", Value::String(self.inner.model.clone())),
            (
                "initialVolume",
                Value::Real(f64::from(self.inner.initial_volume_db)),
            ),
            ("features", Value::Int(FEATURES)),
            ("statusFlags", Value::Int(STATUS_FLAGS)),
            ("deviceID", Value::String("02:00:00:00:00:01".into())),
            ("protocolVersion", Value::String("1.1".into())),
            ("sourceVersion", Value::String("1005.13.2".into())),
        ])
    }

    /// POST /pair-setup: M1 → M2, M3 → M4 (pyatv `hap_transient.py`), with the pairing faults.
    async fn pair_setup(&mut self, req: &Request) -> Out {
        let Ok(tlv) = Tlv8::decode(&req.body) else {
            return bad(req);
        };
        let pair_reply = |body: Vec<u8>| Out::say(ok(req).with_body(PAIR_TYPE, body));
        match tlv.state() {
            Some(1) => {
                if let Some(code) = self.inner.fault(|f| match f {
                    Fault::RefusePairing(code) => Some(*code),
                    _ => None,
                }) {
                    return pair_reply(
                        Tlv8::new()
                            .with(tag::STATE, [2u8])
                            .with(tag::ERROR, [code])
                            .encode(),
                    );
                }
                let mut server = TransientServer::new(TRANSIENT_PIN);
                let (rng, m1) = (self.inner.rng.clone(), req.body.clone());
                // Rule 4: the SRP modpows run off the async runtime.
                let joined = tokio::task::spawn_blocking(move || {
                    let m2 = server.m2(&m1, &*rng);
                    (server, m2)
                })
                .await;
                match joined {
                    Ok((server, Ok(m2))) => {
                        self.server = Some(server);
                        pair_reply(m2)
                    }
                    _ => bad(req),
                }
            }
            Some(3) => {
                let Some(mut server) = self.server.take() else {
                    return bad(req);
                };
                let m3 = req.body.clone();
                let Ok((mut m4, mut key)) =
                    tokio::task::spawn_blocking(move || server.m4(&m3)).await
                else {
                    return bad(req);
                };
                let first_pairing = self.pairings == 0;
                self.pairings += 1;
                let wrong = self.inner.has_fault(|f| match f {
                    Fault::WrongProof => true,
                    Fault::WrongProofOnce => first_pairing,
                    _ => false,
                });
                if wrong {
                    // A 64-byte proof that is not H(A | M1 | K): the sender must refuse it.
                    m4 = Tlv8::new()
                        .with(tag::STATE, [4u8])
                        .with(tag::PROOF, [0xAAu8; 64])
                        .encode();
                    key = None;
                }
                if key.is_some() {
                    self.inner.record(MockEvent::Paired);
                }
                Out {
                    resp: Some(ok(req).with_body(PAIR_TYPE, m4)),
                    key,
                }
            }
            _ => bad(req),
        }
    }

    /// SET_PARAMETER with `volume: <dB>` (`text/parameters`, §2.2 step 8). Other parameters are accepted.
    fn set_parameter(&mut self, req: &Request) -> Out {
        let text = String::from_utf8_lossy(&req.body);
        for line in text.lines() {
            if let Some(value) = line.trim().strip_prefix("volume:") {
                return match value.trim().parse::<f32>() {
                    Ok(db) => {
                        self.inner.record(MockEvent::Volume(db));
                        Out::say(ok(req))
                    }
                    Err(_) => bad(req),
                };
            }
        }
        Out::say(ok(req))
    }

    /// SETUP: the first (no `streams`) opens timing and events, the second opens the audio sockets.
    async fn setup(&mut self, req: &Request) -> Out {
        let busy = self
            .inner
            .busy_left
            .try_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_sub(1));
        if busy.is_ok() {
            return Out::say(reply(req, 453, "Not Enough Bandwidth"));
        }
        let Ok(body) = plist::from_bplist(&req.body) else {
            return bad(req);
        };
        let result = if body.get("streams").is_some() {
            // Like a real HomePod: the stream SETUP waits for the clock sync, and stays
            // unanswered if the sender never answers a timing request.
            if !self.wait_for_timing_answer().await {
                return Out::silent();
            }
            self.setup_stream(&body).await
        } else {
            self.setup_session(&body).await
        };
        match result {
            Ok(value) => plist_reply(req, &value),
            Err(_) => bad(req),
        }
    }

    /// True once the sender has answered one of our timing requests; false after TIMING_WAIT.
    async fn wait_for_timing_answer(&self) -> bool {
        let deadline = tokio::time::Instant::now() + TIMING_WAIT;
        loop {
            if lock(&self.inner.live).timing_answered {
                return true;
            }
            if tokio::time::Instant::now() >= deadline {
                return false;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    /// First SETUP (airplayv2.py `_setup_base`): learn the timing port, answer `eventPort`.
    async fn setup_session(&mut self, body: &Value) -> anyhow::Result<Value> {
        let timing_port = body
            .get("timingPort")
            .and_then(Value::as_int)
            .and_then(|p| u16::try_from(p).ok())
            .ok_or_else(|| anyhow!("no timingPort"))?;
        self.stop_tasks();
        self.first_session = self.inner.sessions.fetch_add(1, Ordering::SeqCst) == 0;

        let timing = udp::bind().await?;
        let timing_local = timing.local_addr()?.port();
        {
            let mut live = lock(&self.inner.live);
            live.timing_sock = Some(timing.clone());
            live.sender_timing = Some(SocketAddr::new(self.peer.ip(), timing_port));
            live.timing_answered = false;
        }
        self.tasks.push(
            self.inner
                .spawn(udp::timing_task(self.inner.clone(), timing)),
        );

        let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
        let event_port = listener.local_addr()?.port();
        if self.first_session && self.inner.has_fault(|f| *f == Fault::NoEventChannel) {
            // Dropping the listener leaves a port that refuses connections.
            drop(listener);
            *lock(&self.inner.event_tx) = None;
        } else {
            let keys = self
                .key
                .as_ref()
                .map(|k| derive_pair(k, EVENTS_SALT, EVENTS_WRITE, EVENTS_READ));
            let (tx, rx) = mpsc::channel(8);
            *lock(&self.inner.event_tx) = Some(tx);
            self.tasks.push(
                self.inner
                    .spawn(event_task(self.inner.clone(), listener, keys, rx)),
            );
        }
        self.inner.record(MockEvent::Setup1 { timing_port });
        Ok(Value::dict(vec![
            ("eventPort", Value::Int(i64::from(event_port))),
            ("timingPort", Value::Int(i64::from(timing_local))),
        ]))
    }

    /// Second SETUP (`setup_audio_stream`): read the stream's parameters, open the data and
    /// control sockets, answer their ports.
    async fn setup_stream(&mut self, body: &Value) -> anyhow::Result<Value> {
        let stream = body
            .get("streams")
            .and_then(Value::as_array)
            .and_then(<[Value]>::first)
            .ok_or_else(|| anyhow!("no streams"))?;
        let int = |key: &str| stream.get(key).and_then(Value::as_int);
        let shk = stream
            .get("shk")
            .and_then(Value::as_data)
            .ok_or_else(|| anyhow!("no shk"))?;
        let control_port = int("controlPort")
            .and_then(|p| u16::try_from(p).ok())
            .ok_or_else(|| anyhow!("no controlPort"))?;
        self.inner.record(MockEvent::Setup2 {
            ct: int("ct").unwrap_or(-1),
            audio_format: int("audioFormat").unwrap_or(-1),
            spf: int("spf").unwrap_or(-1),
            shk_len: shk.len(),
        });
        let key = <[u8; 32]>::try_from(shk).map_err(|_| anyhow!("shk is not 32 bytes"))?;

        let data = udp::bind().await?;
        let control = udp::bind().await?;
        let (data_port, control_local) = (data.local_addr()?.port(), control.local_addr()?.port());
        {
            let mut live = lock(&self.inner.live);
            live.control_sock = Some(control.clone());
            live.sender_control = Some(SocketAddr::new(self.peer.ip(), control_port));
        }
        let plan = self.first_session.then(|| {
            self.inner.fault(|f| match f {
                Fault::DropAfterPackets(n) => Some(DropPlan {
                    after: *n,
                    connection: self.drop_now.clone(),
                }),
                _ => None,
            })
        });
        self.tasks.push(self.inner.spawn(udp::audio_task(
            self.inner.clone(),
            data,
            lar_hap::Key32::from_bytes(key),
            plan.flatten(),
        )));
        self.tasks.push(
            self.inner
                .spawn(udp::control_task(self.inner.clone(), control)),
        );
        Ok(Value::dict(vec![(
            "streams",
            Value::Array(vec![Value::dict(vec![
                ("type", Value::Int(STREAM_TYPE_REALTIME)),
                ("dataPort", Value::Int(i64::from(data_port))),
                ("controlPort", Value::Int(i64::from(control_local))),
            ])]),
        )]))
    }
}

/// An empty body still gets a length, so a keep-alive HTTP/1.1 client knows where the answer ends.
fn finish(resp: Response) -> Response {
    if resp.body.is_empty() && resp.header("Content-Length").is_none() {
        resp.with_header("Content-Length", 0)
    } else {
        resp
    }
}

/// `RTP-Info: seq=1234;rtptime=5678` (pyatv `stream_client.py`, `send_audio`). Missing parts are 0.
fn parse_rtp_info(text: &str) -> (u16, u32) {
    let (mut seq, mut time) = (0, 0);
    for part in text.split(';') {
        match part.trim().split_once('=') {
            Some(("seq", v)) => seq = v.trim().parse().unwrap_or(0),
            Some(("rtptime", v)) => time = v.trim().parse().unwrap_or(0),
            _ => {}
        }
    }
    (seq, time)
}

/// The event channel: waits for the sender to connect, then sends a request whenever asked and
/// reports the status of the answer. The sender answers every request with 200 (§2.2 step 6).
async fn event_task(
    inner: Arc<Inner>,
    listener: TcpListener,
    keys: Option<KeyPair>,
    mut commands: mpsc::Receiver<EventCmd>,
) {
    let Ok((mut stream, _)) = listener.accept().await else {
        return;
    };
    drop(listener);
    inner.record(MockEvent::EventChannelConnected);
    let mut framed = keys.map(FramedSession::new);
    let mut cseq = 0u32;
    while let Some(cmd) = commands.recv().await {
        let result = tokio::time::timeout(
            Duration::from_secs(2),
            event_round(&mut stream, &mut framed, cseq),
        )
        .await
        .unwrap_or_else(|_| Err(anyhow!("the sender did not answer on the event channel")));
        cseq += 1;
        let failed = result.is_err();
        // The asker may have given up; that is fine.
        let _ = cmd.reply.send(result);
        if failed {
            return;
        }
    }
}

/// Sends one `POST /command` and reads one answer.
async fn event_round(
    stream: &mut TcpStream,
    framed: &mut Option<FramedSession>,
    cseq: u32,
) -> anyhow::Result<u16> {
    let req = Request::new("POST", "/command", "RTSP/1.0")
        .with_header("CSeq", cseq)
        .with_header("Content-Length", 0)
        .encode();
    let wire = match framed.as_mut() {
        Some(f) => f.seal(&req),
        None => req,
    };
    stream.write_all(&wire).await?;
    let mut plain = Vec::new();
    let mut buf = vec![0u8; 4096];
    loop {
        let n = stream.read(&mut buf).await?;
        if n == 0 {
            bail!("the event channel closed");
        }
        let bytes = buf.get(..n).unwrap_or_default();
        match framed.as_mut() {
            Some(f) => {
                f.push(bytes);
                plain.extend_from_slice(
                    &f.open_available()
                        .map_err(|e| anyhow!("bad encrypted block: {e}"))?,
                );
            }
            None => plain.extend_from_slice(bytes),
        }
        if let Some((resp, _)) = parse_response(&plain).map_err(|e| anyhow!("{e}"))? {
            return Ok(resp.status);
        }
    }
}
