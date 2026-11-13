//! One whole session with a speaker (open, play, tear down) and the self-test.
//!
//! Wire facts, all from pyatv at commit b277a4c8222e (MIT):
//! - the order connect, plain `GET /info`, pair, first SETUP, event channel, second SETUP:
//!   `protocols/raop/stream_client.py`, `initialize`, and `protocols/raop/protocols/airplayv2.py`,
//!   `setup`;
//! - the first SETUP's plist and the event channel's connect (5 tries, 1 s apart):
//!   `airplayv2.py`, `_setup_base`;
//! - the event channel answering every request with 200 (copying `CSeq` and `Server`, adding
//!   `Content-Length: 0` and `Audio-Latency: 0`): `protocols/airplay/channels.py`, `EventChannel`;
//! - the second SETUP's stream dictionary: `airplayv2.py`, `setup_audio_stream`;
//! - sync loop, then feedback, then RECORD, FLUSH (`Range`, `Session`, `RTP-Info`), then
//!   `SET_PARAMETER volume`; pacing; the end (TEARDOWN with `Session`):
//!   `stream_client.py`, `send_audio`, `_stream_data`;
//! - sync packets every second, first 0x90: `stream_client.py`, `ControlClient._sync_task`;
//! - timing replies: `protocols/raop/protocols/__init__.py`, `TimingServer.datagram_received`;
//! - feedback is `POST /feedback` over RTSP/1.0 every 2 s, and the TEARDOWN / SET_PARAMETER shapes:
//!   `support/rtsp.py`, `RtspSession.feedback`, `teardown`, `set_parameter`.

use std::fmt;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use lar_hap::Key32;
use lar_hap::cipher::FramedSession;
use lar_hap::kdf::KeyPair;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpStream, UdpSocket};
use tokio::sync::{mpsc, oneshot};
use tokio::task::AbortHandle;
use tokio::time::{Instant, MissedTickBehavior, interval};

use crate::audio::{Clip, Packetizer};
use crate::conn::{ConnTiming, Connection, SenderIds};
use crate::consts::{
    AUDIO_FORMAT_PCM_44100_16_2, BPLIST_TYPE, COMPRESSION_PCM, FRAMES_PER_PACKET, LATENCY_MAX,
    LATENCY_MIN, SAMPLE_RATE, STOP_TIMEOUT, STREAM_TYPE_REALTIME,
};
use crate::rtp::NtpTime;
use crate::rtsp::{Request, Response, parse_request};
use crate::stream::{StreamParams, Streamer, timing_reply};
use crate::{
    AirPlayError, Command, PlayEnd, PlayOptions, Random, SenderIdentity, Target, plist,
    volume_to_db,
};

/// Timings tests can shorten. Default: the values in consts.rs and §2.2.
#[derive(Clone, Debug, PartialEq)]
pub struct SessionTiming {
    /// Connection timeouts.
    pub conn: ConnTiming,
    /// How often POST /feedback goes out: 2 s.
    pub feedback_every: Duration,
    /// How often a sync packet goes out: 1 s.
    pub sync_every: Duration,
    /// Missed feedbacks in a row that end the session: 3.
    pub feedback_misses: u32,
    /// How often to try the event channel's connection: 5.
    pub event_connect_tries: u32,
    /// The wait between those tries: 1 s.
    pub event_retry: Duration,
}

impl Default for SessionTiming {
    fn default() -> Self {
        Self {
            conn: ConnTiming::default(),
            feedback_every: Duration::from_secs(2),
            sync_every: Duration::from_secs(1),
            feedback_misses: 3,
            event_connect_tries: 5,
            event_retry: Duration::from_secs(1),
        }
    }
}

/// Who we are, where randomness comes from, and the timings.
#[derive(Clone)] // Debug omits rng
pub struct SessionConfig {
    /// What the speaker is told in SETUP.
    pub identity: SenderIdentity,
    /// The source of random bytes.
    pub rng: Arc<dyn Random>,
    /// The timings.
    pub timing: SessionTiming,
}

impl fmt::Debug for SessionConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SessionConfig")
            .field("identity", &self.identity)
            .field("timing", &self.timing)
            .finish_non_exhaustive()
    }
}

/// Aborts its tasks when dropped, so that dropping a session or a playing future stops every helper
/// task and closes every socket they own (§4 rule 4: nothing outlives its owner).
struct Aborter(Vec<AbortHandle>);

impl Drop for Aborter {
    fn drop(&mut self) {
        for h in &self.0 {
            h.abort();
        }
    }
}

/// An open, paired session that has done both SETUPs and is ready to play.
pub struct Session {
    conn: Connection,
    info: plist::Value,
    audio: UdpSocket,
    control: UdpSocket,
    /// Answers the speaker's NTP timing requests from before the first SETUP: the speaker syncs its
    /// clock before it answers the second SETUP (found on a real HomePod, 2026-11-13).
    timing_task: Aborter,
    /// `initialVolume` from the plain GET /info, in dB (D87).
    initial_volume: Option<f32>,
    stream_key: Key32,
    event_task: Option<Aborter>,
    cfg: SessionConfig,
    /// Where the speaker wants audio packets (`dataPort`).
    data_addr: SocketAddr,
    /// Where the speaker wants sync packets (`controlPort`).
    control_addr: SocketAddr,
    /// The `Session` header of a SETUP answer, if it had one (otherwise 0 is sent, as pyatv does).
    rtsp_session: Option<String>,
}

/// A bplist request over RTSP/1.0.
fn rtsp(method: &str, uri: &str) -> Request {
    Request::new(method, uri, "RTSP/1.0")
}

/// 16 random bytes as an upper-case UUID, for `sessionUUID` (pyatv `str(uuid4()).upper()`).
fn random_uuid(rng: &dyn Random) -> String {
    let mut b = [0u8; 16];
    rng.fill(&mut b);
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    let hex: Vec<String> = b.iter().map(|x| format!("{x:02X}")).collect();
    format!(
        "{}-{}-{}-{}-{}",
        hex[0..4].concat(),
        hex[4..6].concat(),
        hex[6..8].concat(),
        hex[8..10].concat(),
        hex[10..16].concat()
    )
}

fn io_err(e: std::io::Error) -> AirPlayError {
    AirPlayError::Io(e.to_string())
}

fn port_of(value: &plist::Value, key: &str) -> Result<u16, AirPlayError> {
    value
        .get(key)
        .and_then(plist::Value::as_int)
        .and_then(|p| u16::try_from(p).ok())
        .filter(|p| *p != 0)
        .ok_or_else(|| AirPlayError::Protocol(format!("the SETUP answer has no usable {key}")))
}

fn millis(since: Instant) -> u32 {
    u32::try_from(since.elapsed().as_millis()).unwrap_or(u32::MAX)
}

/// The event channel (channels.py, `EventChannel.handle_received`): the speaker sends requests;
/// answer each with 200 so it stays content. Ends when the speaker closes it or sends garbage.
async fn event_loop(mut stream: TcpStream, keys: KeyPair) {
    let mut framed = FramedSession::new(keys);
    let mut plain: Vec<u8> = Vec::new();
    let mut buf = [0u8; 4096];
    loop {
        let Ok(n) = stream.read(&mut buf).await else {
            return;
        };
        if n == 0 {
            return;
        }
        framed.push(&buf[..n]);
        match framed.open_available() {
            Ok(bytes) => plain.extend_from_slice(&bytes),
            Err(_) => return,
        }
        loop {
            let (req, used) = match parse_request(&plain) {
                Ok(Some(parsed)) => parsed,
                Ok(None) => break,
                Err(_) => return,
            };
            plain.drain(..used);
            tracing::debug!(method = %req.method, "event channel request");
            let mut reply = Response::new(&req.protocol, 200, "OK")
                .with_header("Content-Length", 0)
                .with_header("Audio-Latency", 0);
            if let Some(server) = req.header("Server") {
                reply = reply.with_header("Server", server);
            }
            if let Some(cseq) = req.header("CSeq") {
                reply = reply.with_header("CSeq", cseq);
            }
            if stream
                .write_all(&framed.seal(&reply.encode()))
                .await
                .is_err()
            {
                return;
            }
        }
    }
}

/// One request for the task that owns the connection.
struct Job {
    req: Request,
    reply: oneshot::Sender<Result<Response, AirPlayError>>,
    /// A feedback may be dropped when something more important arrives.
    cancellable: bool,
}

/// Owns the connection while a play runs, so that a slow answer to one request never stops the audio.
/// A cancellable job (feedback) is abandoned when another job arrives; its late answer is ignored
/// by the connection (it matches responses by CSeq).
async fn connection_actor(mut conn: Connection, mut jobs: mpsc::Receiver<Job>) -> Connection {
    let mut pending: Option<Job> = None;
    loop {
        let job = match pending.take() {
            Some(j) => j,
            None => match jobs.recv().await {
                Some(j) => j,
                None => return conn,
            },
        };
        let Job {
            req,
            reply,
            cancellable,
        } = job;
        if cancellable {
            tokio::select! {
                r = conn.request(req) => {
                    // The asker may have gone; nothing to do then.
                    let _ = reply.send(r);
                }
                next = jobs.recv() => match next {
                    Some(n) => pending = Some(n),
                    None => return conn,
                },
            }
        } else {
            let _ = reply.send(conn.request(req).await);
        }
    }
}

/// Queues a request and returns where its answer will arrive.
fn queue(
    jobs: &mpsc::Sender<Job>,
    req: Request,
    cancellable: bool,
) -> Result<oneshot::Receiver<Result<Response, AirPlayError>>, AirPlayError> {
    let (reply, answer) = oneshot::channel();
    jobs.try_send(Job {
        req,
        reply,
        cancellable,
    })
    .map_err(|_| AirPlayError::Closed)?;
    Ok(answer)
}

/// Queues a request and waits for its answer.
async fn call(jobs: &mpsc::Sender<Job>, req: Request) -> Result<Response, AirPlayError> {
    queue(jobs, req, false)?
        .await
        .map_err(|_| AirPlayError::Closed)?
}

/// `SET_PARAMETER` with `volume: <dB>` (support/rtsp.py, `set_parameter`).
fn volume_request(uri: &str, db: f32) -> Request {
    rtsp("SET_PARAMETER", uri).with_body("text/parameters", format!("volume: {db}").into_bytes())
}

impl Session {
    /// Connect, plain GET /info, pair, first SETUP, event channel, second SETUP (§2.2 steps 2–7).
    pub async fn open(target: &Target, cfg: &SessionConfig) -> Result<Session, AirPlayError> {
        Self::open_timed(target, cfg).await.map(|(s, _, _)| s)
    }

    /// `open`, plus the milliseconds spent connecting (with the plain /info) and pairing.
    async fn open_timed(
        target: &Target,
        cfg: &SessionConfig,
    ) -> Result<(Session, u32, u32), AirPlayError> {
        let t0 = Instant::now();
        let ids = SenderIds::random(&*cfg.rng);
        let session_id = ids.session_id;
        let mut conn = Connection::connect(target.addr, ids, cfg.timing.conn.clone()).await?;
        // stream_client.py, initialize: GET /info comes first, in plain text.
        let info = conn.info().await?;
        let initial_volume = info
            .get("initialVolume")
            .and_then(plist::Value::as_real)
            .map(|v| v as f32);
        let connect_ms = millis(t0);

        let t1 = Instant::now();
        conn.pair_transient(cfg.rng.clone()).await?;
        let pair_ms = millis(t1);

        // initialize: the control and timing sockets exist before the first SETUP, which names them.
        let local_ip = conn.local_addr().ip();
        let timing = UdpSocket::bind((local_ip, 0)).await.map_err(io_err)?;
        let control = UdpSocket::bind((local_ip, 0)).await.map_err(io_err)?;
        let audio = UdpSocket::bind((local_ip, 0)).await.map_err(io_err)?;
        let timing_port = timing.local_addr().map_err(io_err)?.port();
        // pyatv starts its TimingServer here, before any SETUP.
        let timing_task = Aborter(vec![
            tokio::spawn(timing_responder(Arc::new(timing))).abort_handle(),
        ]);
        let control_port = control.local_addr().map_err(io_err)?.port();
        let uri = conn.uri();

        // airplayv2.py, _setup_base: the plist, key for key. `deviceID` and `macAddress` are the
        // sender's locally administered id (D90); the model and versions are pyatv's.
        let identity = &cfg.identity;
        let body = plist::Value::dict(vec![
            ("deviceID", plist::Value::String(identity.device_id.clone())),
            ("sessionUUID", plist::Value::String(random_uuid(&*cfg.rng))),
            ("timingPort", plist::Value::Int(i64::from(timing_port))),
            ("timingProtocol", plist::Value::String("NTP".into())),
            ("isMultiSelectAirPlay", plist::Value::Bool(true)),
            ("groupContainsGroupLeader", plist::Value::Bool(false)),
            (
                "macAddress",
                plist::Value::String(identity.device_id.clone()),
            ),
            ("model", plist::Value::String("iPhone14,3".into())),
            ("name", plist::Value::String(identity.name.clone())),
            ("osBuildVersion", plist::Value::String("20F66".into())),
            ("osName", plist::Value::String("iPhone OS".into())),
            ("osVersion", plist::Value::String("16.5".into())),
            ("senderSupportsRelay", plist::Value::Bool(false)),
            ("sourceVersion", plist::Value::String("690.7.1".into())),
            ("statsCollectionEnabled", plist::Value::Bool(false)),
        ]);
        let resp = conn
            .request(rtsp("SETUP", &uri).with_body(BPLIST_TYPE, plist::to_bplist(&body)))
            .await?;
        let mut rtsp_session = resp.header("Session").map(|s| s.trim().to_string());
        let answer = parse_plist(&resp)?;
        let event_port = port_of(&answer, "eventPort")?;

        // _setup_base: connect to the event port, up to 5 times, 1 s apart (the speaker may need a moment).
        let event_addr = SocketAddr::new(target.addr.ip(), event_port);
        let stream = connect_events(event_addr, &cfg.timing).await?;
        let keys = conn
            .event_keys()
            .ok_or_else(|| AirPlayError::Protocol("the connection is not paired".into()))?;
        let event_task = Aborter(vec![tokio::spawn(event_loop(stream, keys)).abort_handle()]);

        // setup_audio_stream: one stream of type 96. The key is random here; pyatv derives it from
        // the event keys, but the speaker only learns it from this plist, so either works.
        let mut shk = [0u8; 32];
        cfg.rng.fill(&mut shk);
        let stream = plist::Value::dict(vec![
            (
                "audioFormat",
                plist::Value::Int(AUDIO_FORMAT_PCM_44100_16_2),
            ),
            ("audioMode", plist::Value::String("default".into())),
            ("controlPort", plist::Value::Int(i64::from(control_port))),
            ("ct", plist::Value::Int(COMPRESSION_PCM)),
            ("isMedia", plist::Value::Bool(true)),
            ("latencyMax", plist::Value::Int(LATENCY_MAX)),
            ("latencyMin", plist::Value::Int(LATENCY_MIN)),
            ("shk", plist::Value::Data(shk.to_vec())),
            ("spf", plist::Value::Int(i64::from(FRAMES_PER_PACKET))),
            ("sr", plist::Value::Int(i64::from(SAMPLE_RATE))),
            ("type", plist::Value::Int(STREAM_TYPE_REALTIME)),
            ("supportsDynamicStreamID", plist::Value::Bool(false)),
            (
                "streamConnectionID",
                plist::Value::Int(i64::from(session_id)),
            ),
        ]);
        let body = plist::Value::dict(vec![("streams", plist::Value::Array(vec![stream]))]);
        let resp = conn
            .request(rtsp("SETUP", &uri).with_body(BPLIST_TYPE, plist::to_bplist(&body)))
            .await?;
        if let Some(s) = resp.header("Session") {
            rtsp_session = Some(s.trim().to_string());
        }
        let answer = parse_plist(&resp)?;
        let first = answer
            .get("streams")
            .and_then(plist::Value::as_array)
            .and_then(<[plist::Value]>::first)
            .ok_or_else(|| AirPlayError::Protocol("the SETUP answer has no streams".into()))?;
        let data_port = port_of(first, "dataPort")?;
        let speaker_control = port_of(first, "controlPort")?;
        let ip = target.addr.ip();

        Ok((
            Session {
                conn,
                info,
                audio,
                control,
                timing_task,
                initial_volume,
                stream_key: Key32::from_bytes(shk),
                event_task: Some(event_task),
                cfg: cfg.clone(),
                data_addr: SocketAddr::new(ip, data_port),
                control_addr: SocketAddr::new(ip, speaker_control),
                rtsp_session,
            },
            connect_ms,
            pair_ms,
        ))
    }

    /// §2.2 steps 8–12. Sends on `started` after the first audio packet is out. Plays until the clip ends,
    /// a Stop arrives or an error. Always restores the initial volume (D87) and sends FLUSH and TEARDOWN,
    /// within STOP_TIMEOUT. Three missed feedbacks in a row, or the TCP connection closing, end it with an error.
    pub async fn play(
        self,
        clip: Clip,
        opts: PlayOptions,
        mut commands: mpsc::Receiver<Command>,
        started: oneshot::Sender<()>,
    ) -> Result<PlayEnd, AirPlayError> {
        let Session {
            conn,
            info: _,
            audio,
            control,
            timing_task,
            initial_volume,
            stream_key,
            event_task,
            cfg,
            data_addr,
            control_addr,
            rtsp_session,
        } = self;
        let t = cfg.timing.clone();
        let uri = conn.uri();
        let session_id = conn.ids().session_id;
        let session_header = rtsp_session.unwrap_or_else(|| "0".to_string());

        // The helpers stop when this function ends or its future is dropped; the event channel's
        // guard moves in here too.
        let (jobs, job_rx) = mpsc::channel::<Job>(32);
        let actor = tokio::spawn(connection_actor(conn, job_rx));
        let _guard = Aborter(vec![actor.abort_handle()]);
        let _timing_guard = timing_task;
        let _event_guard = event_task;

        // The first packet's sequence number is random, as in pyatv's StreamContext.reset.
        let mut seq = [0u8; 2];
        cfg.rng.fill(&mut seq);
        let params = StreamParams {
            ssrc: session_id,
            first_seq: u16::from_be_bytes(seq),
            audio_key: stream_key,
            start_ntp: NtpTime::from_unix(now_unix()),
        };
        let mut streamer = Streamer::new(params, Packetizer::new(clip, opts.repeat));
        let mut volume_changed = false;
        let mut started = Some(started);

        let outcome: Result<PlayEnd, AirPlayError> = async {
            // stream_client.py, send_audio: RECORD, FLUSH, then the volume. (pyatv starts the feedback
            // task just before RECORD; here its first request goes right after, which the speaker can't tell apart.)
            call(&jobs, rtsp("RECORD", &uri)).await?;
            let flush = rtsp("FLUSH", &uri)
                .with_header("Range", "npt=0-")
                .with_header("Session", &session_header)
                .with_header(
                    "RTP-Info",
                    format!("seq={};rtptime={}", streamer.next_seq(), streamer.rtp_time()),
                );
            call(&jobs, flush).await?;
            if let Some(v) = opts.volume {
                volume_changed = true;
                call(&jobs, volume_request(&uri, volume_to_db(v))).await?;
            }

            let start = Instant::now();
            // Batches of 3 packets (D91).
            let mut pace = interval(Duration::from_micros(
                3 * u64::from(FRAMES_PER_PACKET) * 1_000_000 / u64::from(SAMPLE_RATE),
            ));
            pace.set_missed_tick_behavior(MissedTickBehavior::Delay);
            let mut sync_tick = interval(t.sync_every);
            sync_tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
            let mut fb_tick = interval(t.feedback_every);
            fb_tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
            let mut fb_pending: Option<oneshot::Receiver<Result<Response, AirPlayError>>> = None;
            let mut misses = 0u32;
            let mut commands_open = true;
            let mut buf = [0u8; 2048];

            loop {
                tokio::select! {
                    _ = pace.tick() => {
                        let batch = streamer.due(start.elapsed());
                        for packet in &batch {
                            // UDP is best effort: a lost packet is the speaker's to ask for again.
                            crate::conn::tap_udp("audio", packet.len());
                            if let Err(e) = audio.send_to(packet, data_addr).await {
                                tracing::trace!(error = %e, "audio send failed");
                            }
                        }
                        if !batch.is_empty()
                            && let Some(s) = started.take()
                        {
                            let _ = s.send(());
                        }
                        if streamer.finished() {
                            return Ok(PlayEnd::Finished);
                        }
                    }
                    _ = sync_tick.tick() => {
                        crate::conn::tap_udp("sync", 20);
                        if let Err(e) = control.send_to(&streamer.sync(), control_addr).await {
                            tracing::trace!(error = %e, "sync send failed");
                        }
                    }
                    got = control.recv_from(&mut buf) => {
                        if let Ok((n, from)) = got {
                            crate::conn::tap_udp("retransmit", n);
                            for reply in streamer.on_control(&buf[..n]) {
                                let _ = control.send_to(&reply, from).await;
                            }
                        }
                    }
                    _ = fb_tick.tick() => {
                        if fb_pending.is_none() {
                            fb_pending = Some(queue(&jobs, rtsp("POST", "/feedback"), true)?);
                        }
                    }
                    res = async {
                        match fb_pending.as_mut() {
                            Some(rx) => rx.await,
                            None => std::future::pending().await,
                        }
                    } => {
                        fb_pending = None;
                        match res {
                            Ok(Ok(_)) => misses = 0,
                            Ok(Err(e @ (AirPlayError::Closed | AirPlayError::Io(_)))) => return Err(e),
                            Ok(Err(e)) => {
                                tracing::debug!(error = %e, "feedback failed");
                                misses += 1;
                                if misses >= t.feedback_misses {
                                    return Err(AirPlayError::Timeout("feedback".into()));
                                }
                            }
                            // Abandoned for a more important request; not a miss.
                            Err(_) => {}
                        }
                    }
                    cmd = commands.recv(), if commands_open => match cmd {
                        Some(Command::Stop) => return Ok(PlayEnd::Stopped),
                        Some(Command::SetVolume(v)) => {
                            volume_changed = true;
                            // Queued, not awaited: the answer doesn't matter and audio must not wait.
                            queue(&jobs, volume_request(&uri, volume_to_db(v)), false)?;
                        }
                        None => commands_open = false,
                    },
                }
            }
        }
        .await;

        // The end (D87, D88): restore the volume, FLUSH, TEARDOWN, within STOP_TIMEOUT. A closed
        // connection can't hear any of it.
        let can_talk = !matches!(outcome, Err(AirPlayError::Closed | AirPlayError::Io(_)));
        let finished = tokio::time::timeout(STOP_TIMEOUT, async {
            if can_talk {
                // D88: FLUSH first, so buffered audio stops before the volume changes.
                let flush = rtsp("FLUSH", &uri)
                    .with_header("Range", "npt=0-")
                    .with_header("Session", &session_header)
                    .with_header(
                        "RTP-Info",
                        format!(
                            "seq={};rtptime={}",
                            streamer.next_seq(),
                            streamer.rtp_time()
                        ),
                    );
                let _ = call(&jobs, flush).await;
                if let (true, Some(db)) = (volume_changed, initial_volume) {
                    let _ = call(&jobs, volume_request(&uri, db)).await;
                }
                // support/rtsp.py, teardown: the Session header, no body.
                let _ = call(
                    &jobs,
                    rtsp("TEARDOWN", &uri).with_header("Session", &session_header),
                )
                .await;
            }
            drop(jobs);
            actor.await.ok()
        })
        .await;
        if let Ok(Some(conn)) = finished {
            conn.close().await;
        }
        outcome
    }

    /// The speaker's GET /info.
    pub fn info(&self) -> &plist::Value {
        &self.info
    }
}

/// Answers the speaker's NTP timing requests (pyatv `TimingServer`). Ends if the socket breaks.
async fn timing_responder(sock: Arc<UdpSocket>) {
    let mut buf = [0u8; 2048];
    loop {
        let Ok((n, from)) = sock.recv_from(&mut buf).await else {
            return;
        };
        crate::conn::tap_udp("timing", n);
        if let Some(reply) = timing_reply(&buf[..n], NtpTime::from_unix(now_unix())) {
            let _ = sock.send_to(&reply, from).await;
        }
    }
}

fn now_unix() -> Duration {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
}

fn parse_plist(resp: &Response) -> Result<plist::Value, AirPlayError> {
    plist::from_bplist(&resp.body)
        .map_err(|e| AirPlayError::Protocol(format!("the SETUP answer is not a plist: {e}")))
}

/// Connects to the event port, `event_connect_tries` times, `event_retry` apart.
async fn connect_events(addr: SocketAddr, t: &SessionTiming) -> Result<TcpStream, AirPlayError> {
    for attempt in 0..t.event_connect_tries.max(1) {
        if attempt > 0 {
            tokio::time::sleep(t.event_retry).await;
        }
        if let Ok(Ok(stream)) = tokio::time::timeout(t.conn.connect, TcpStream::connect(addr)).await
        {
            // Small messages: don't let Nagle hold them back. Failing to set it is harmless.
            let _ = stream.set_nodelay(true);
            return Ok(stream);
        }
    }
    Err(AirPlayError::Unreachable(format!("{addr} (event channel)")))
}

/// What a self-test measured.
#[derive(Clone, Debug, PartialEq)]
pub struct SelfTestReport {
    /// The speaker's name.
    pub name: String,
    /// Its model, from /info.
    pub model: Option<String>,
    /// Its source version, from /info.
    pub source_version: Option<String>,
    /// Milliseconds to connect.
    pub connect_ms: u32,
    /// Milliseconds to pair.
    pub pair_ms: u32,
    /// Milliseconds to start streaming (deep test only).
    pub stream_ms: Option<u32>,
}

/// Light: connect, GET /info, pair, encrypted GET /info, close. Deep: a whole session that plays 1 s of
/// silence at volume 0.0 (D89).
pub async fn self_test(
    target: &Target,
    cfg: &SessionConfig,
    deep: bool,
) -> Result<SelfTestReport, AirPlayError> {
    let text = |info: &plist::Value, key: &str| {
        info.get(key)
            .and_then(plist::Value::as_str)
            .map(str::to_string)
    };
    if !deep {
        let t0 = Instant::now();
        let ids = SenderIds::random(&*cfg.rng);
        let mut conn = Connection::connect(target.addr, ids, cfg.timing.conn.clone()).await?;
        let info = conn.info().await?;
        let connect_ms = millis(t0);
        let t1 = Instant::now();
        conn.pair_transient(cfg.rng.clone()).await?;
        let pair_ms = millis(t1);
        // The encrypted GET /info proves the Control keys work.
        conn.info().await?;
        conn.close().await;
        return Ok(SelfTestReport {
            name: target.name.clone(),
            model: text(&info, "model"),
            source_version: text(&info, "sourceVersion"),
            connect_ms,
            pair_ms,
            stream_ms: None,
        });
    }

    let (session, connect_ms, pair_ms) = Session::open_timed(target, cfg).await?;
    let (model, source_version) = (
        text(session.info(), "model"),
        text(session.info(), "sourceVersion"),
    );
    let opts = PlayOptions {
        volume: Some(0.0),
        repeat: crate::Repeat::Once,
        max_duration: None,
    };
    // Held open so the play isn't taken for abandoned.
    let (_commands_tx, commands) = mpsc::channel(1);
    let (started_tx, mut started_rx) = oneshot::channel();
    let t2 = Instant::now();
    let play = session.play(Clip::silence(1000), opts, commands, started_tx);
    tokio::pin!(play);
    let mut stream_ms = None;
    let mut waiting = true;
    let end = loop {
        tokio::select! {
            res = &mut play => break res,
            got = &mut started_rx, if waiting => {
                waiting = false;
                if got.is_ok() {
                    stream_ms = Some(millis(t2));
                }
            }
        }
    };
    end?;
    Ok(SelfTestReport {
        name: target.name.clone(),
        model,
        source_version,
        connect_ms,
        pair_ms,
        stream_ms,
    })
}
