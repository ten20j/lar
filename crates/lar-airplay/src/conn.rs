//! One RTSP/HTTP connection to a speaker, with transient pairing and encryption.
//!
//! Wire facts, all from pyatv at commit b277a4c8222e (MIT):
//! - request headers, CSeq from 0, 4 s response timeout: `support/rtsp.py`, `RtspSession.exchange`;
//! - `GET /info` over RTSP/1.0: `support/rtsp.py`, `RtspSession.info`;
//! - `POST /pair-pin-start`, `POST /pair-setup` twice, and their headers (`User-Agent: AirPlay/320.20`,
//!   `Connection: keep-alive`, `X-Apple-HKP: 4`, `Content-Type: application/octet-stream`):
//!   `protocols/airplay/auth/hap_transient.py`, `AirPlayHapTransientPairingProcedure.start_pairing`
//!   and `finish_pairing`;
//! - Control keys (`Control-Salt`, write then read): `protocols/airplay/auth/__init__.py`,
//!   `verify_connection`; framing: `auth/hap_session.py`;
//! - event keys, reversed: `protocols/raop/protocols/airplayv2.py`, `setup`;
//! - the URI `rtsp://<local IP>/<session id>`: `support/rtsp.py`, `RtspSession.__init__`.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use lar_hap::SessionKey;
use lar_hap::cipher::FramedSession;
use lar_hap::kdf::{KeyPair, derive_pair};
use lar_hap::pairing::{PairingError, TransientClient};
use lar_hap::tlv8::ErrorCode;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpStream;

use crate::consts::{
    CONTROL_READ, CONTROL_SALT, CONTROL_WRITE, EVENTS_READ, EVENTS_SALT, EVENTS_WRITE,
    HKP_TRANSIENT, PAIR_USER_AGENT, USER_AGENT,
};
use crate::rtsp::{Request, Response, RtspError, parse_request, parse_response};
use crate::{AirPlayError, Random, plist};

/// Reports one whole RTSP message, as plain bytes, to the `lar_airplay::tap` trace target (`airplay-cli --capture`).
pub(crate) fn tap_rtsp(dir: &'static str, wire: &[u8]) {
    if tracing::event_enabled!(target: "lar_airplay::tap", tracing::Level::TRACE) {
        let hex: String = wire.iter().map(|b| format!("{b:02x}")).collect();
        tracing::trace!(target: "lar_airplay::tap", dir, wire = %hex);
    }
}

/// Reports one UDP packet (`audio`, `sync`, `timing` or `retransmit`) to the `lar_airplay::tap` target.
pub(crate) fn tap_udp(kind: &'static str, len: usize) {
    tracing::trace!(target: "lar_airplay::tap", kind, len);
}

/// Bytes read from the socket per call.
const READ_CHUNK: usize = 4096;
/// Content type of the pair-setup bodies (hap_transient.py).
const PAIR_TYPE: &str = "application/octet-stream";
/// Two tries in all: the first and the D81 retry.
const PAIR_TRIES: u32 = 2;

/// One message from the speaker.
enum Incoming {
    Response(Response),
    Request(Request),
}

/// Ids that tie one sender's requests together (§2.2, last paragraph).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SenderIds {
    /// The DACP-ID header, 16 hex digits.
    pub dacp_id: String,
    /// The Active-Remote header.
    pub active_remote: u32,
    /// The session number in the RTSP URI.
    pub session_id: u32,
}

impl SenderIds {
    /// New random ids.
    pub fn random(rng: &dyn Random) -> Self {
        let mut dacp = [0u8; 8];
        rng.fill(&mut dacp);
        let mut remote = [0u8; 4];
        rng.fill(&mut remote);
        let mut session = [0u8; 4];
        rng.fill(&mut session);
        Self {
            // 64 random bits as 16 uppercase hex digits (support/rtsp.py, RtspSession.__init__).
            dacp_id: dacp.iter().map(|b| format!("{b:02X}")).collect(),
            active_remote: u32::from_be_bytes(remote),
            session_id: u32::from_be_bytes(session),
        }
    }
}

/// How long a connection waits.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConnTiming {
    /// For the TCP connect: 3 s.
    pub connect: Duration,
    /// For each response: 4 s (pyatv support/rtsp.py, exchange).
    pub response: Duration,
}

impl Default for ConnTiming {
    fn default() -> Self {
        Self {
            connect: Duration::from_secs(3),
            response: Duration::from_secs(4),
        }
    }
}

/// One RTSP/HTTP connection to a speaker. Generic so tests can use tokio::io::duplex.
pub struct Connection<S = TcpStream> {
    stream: S,
    framed: Option<FramedSession>,
    cseq: u32,
    ids: SenderIds,
    timing: ConnTiming,
    local: SocketAddr,
    peer: SocketAddr,
    key: Option<SessionKey>,
    /// Plain bytes received and not yet parsed (already decrypted, once paired).
    rbuf: Vec<u8>,
}

impl Connection<TcpStream> {
    /// Connects over TCP, within `timing.connect`.
    pub async fn connect(
        addr: SocketAddr,
        ids: SenderIds,
        timing: ConnTiming,
    ) -> Result<Self, AirPlayError> {
        let stream = match tokio::time::timeout(timing.connect, TcpStream::connect(addr)).await {
            Ok(Ok(s)) => s,
            Ok(Err(_)) | Err(_) => return Err(AirPlayError::Unreachable(addr.to_string())),
        };
        // Small RTSP messages: don't let Nagle hold them back. Failing to set it is harmless.
        let _ = stream.set_nodelay(true);
        let local = stream
            .local_addr()
            .map_err(|e| AirPlayError::Io(e.to_string()))?;
        Ok(Self::from_stream(stream, local, addr, ids, timing))
    }
}

impl<S: AsyncRead + AsyncWrite + Unpin + Send> Connection<S> {
    /// Wraps an open stream.
    pub fn from_stream(
        stream: S,
        local: SocketAddr,
        peer: SocketAddr,
        ids: SenderIds,
        timing: ConnTiming,
    ) -> Self {
        Self {
            stream,
            framed: None,
            cseq: 0,
            ids,
            timing,
            local,
            peer,
            key: None,
            rbuf: Vec::new(),
        }
    }

    /// Transient pair-setup (§2.2 step 3), then every byte both ways is encrypted with the Control keys.
    /// The SRP math runs on spawn_blocking. Retried once with fresh randomness after BadProof or
    /// Refused(Authentication) (D81).
    pub async fn pair_transient(&mut self, rng: Arc<dyn Random>) -> Result<(), AirPlayError> {
        let mut last = None;
        for _ in 0..PAIR_TRIES {
            match self.pair_once(rng.clone()).await {
                Ok(key) => {
                    // auth/__init__.py, verify_connection: Control-Salt, write key then read key.
                    let keys = derive_pair(&key, CONTROL_SALT, CONTROL_WRITE, CONTROL_READ);
                    self.rbuf.clear();
                    self.framed = Some(FramedSession::new(keys));
                    self.key = Some(key);
                    return Ok(());
                }
                Err(PairFail::Retry(e)) => last = Some(e),
                Err(PairFail::Fatal(e)) => return Err(e),
            }
        }
        Err(last.unwrap_or_else(|| AirPlayError::Pairing("no attempt was made".into())))
    }

    /// One run of hap_transient.py: POST /pair-pin-start, POST /pair-setup (M1), POST /pair-setup (M3).
    async fn pair_once(&mut self, rng: Arc<dyn Random>) -> Result<SessionKey, PairFail> {
        let mut client = TransientClient::new();
        // pyatv ignores the answer to /pair-pin-start; it only has to arrive.
        self.post("/pair-pin-start", Vec::new(), false).await?;
        let m1 = client.m1();
        let m2 = self.post("/pair-setup", m1, true).await?.body;
        // The 3,072-bit modpows must not run on the async runtime (rule 4).
        let (mut client, m3) = tokio::task::spawn_blocking(move || {
            let m3 = client.m3(&m2, &*rng);
            (client, m3)
        })
        .await
        .map_err(|_| PairFail::Fatal(AirPlayError::Pairing("the SRP task stopped".into())))?;
        let m3 = m3.map_err(pairing_fail)?;
        let m4 = self.post("/pair-setup", m3, true).await?.body;
        client.finish(&m4).map_err(pairing_fail)
    }

    /// A pair-setup style POST over HTTP/1.1 with pyatv's headers (hap_transient.py).
    async fn post(&mut self, path: &str, body: Vec<u8>, check: bool) -> Result<Response, PairFail> {
        let req = Request::new("POST", path, "HTTP/1.1")
            .with_header("User-Agent", PAIR_USER_AGENT)
            .with_header("Connection", "keep-alive")
            .with_header("X-Apple-HKP", HKP_TRANSIENT);
        let req = if body.is_empty() {
            // An HTTP/1.1 POST states its length even when it is 0.
            req.with_header("Content-Type", PAIR_TYPE)
                .with_header("Content-Length", 0)
        } else {
            req.with_body(PAIR_TYPE, body)
        };
        let resp = self.exchange(req, None).await?;
        if check {
            check_status("POST", &resp)?;
        }
        Ok(resp)
    }

    /// Adds CSeq, User-Agent, DACP-ID, Active-Remote and Client-Instance, then waits for the response with the
    /// same CSeq. A request from the speaker in between is answered 200 OK. 453 → Busy; another non-2xx → Status.
    pub async fn request(&mut self, req: Request) -> Result<Response, AirPlayError> {
        // support/rtsp.py, exchange: CSeq from 0; Client-Instance is the same as DACP-ID.
        let cseq = self.cseq;
        self.cseq = self.cseq.wrapping_add(1);
        let method = req.method.clone();
        let req = req
            .with_header("CSeq", cseq)
            .with_header("User-Agent", USER_AGENT)
            .with_header("DACP-ID", &self.ids.dacp_id)
            .with_header("Active-Remote", self.ids.active_remote)
            .with_header("Client-Instance", &self.ids.dacp_id);
        let resp = self.exchange(req, Some(cseq)).await?;
        check_status(&method, &resp)?;
        Ok(resp)
    }

    /// GET /info, plain or encrypted, whichever the connection is at.
    pub async fn info(&mut self) -> Result<plist::Value, AirPlayError> {
        // support/rtsp.py, info: GET /info over RTSP/1.0.
        let resp = self
            .request(Request::new("GET", "/info", "RTSP/1.0"))
            .await?;
        plist::from_bplist(&resp.body)
            .map_err(|e| AirPlayError::Protocol(format!("the /info answer is not a plist: {e}")))
    }

    /// rtsp://<local IP>/<session id>
    pub fn uri(&self) -> String {
        format!("rtsp://{}/{}", self.local.ip(), self.ids.session_id)
    }

    /// Our end of the connection.
    pub fn local_addr(&self) -> SocketAddr {
        self.local
    }

    /// The speaker's end of the connection.
    pub fn peer_addr(&self) -> SocketAddr {
        self.peer
    }

    /// The ids this connection sends.
    pub fn ids(&self) -> &SenderIds {
        &self.ids
    }

    /// The event channel's keys, reversed as pyatv does (§2.2 step 6). None before pairing.
    pub fn event_keys(&self) -> Option<KeyPair> {
        // airplayv2.py, setup: the sender writes with the "read" key and reads with the "write" key.
        self.key
            .as_ref()
            .map(|k| derive_pair(k, EVENTS_SALT, EVENTS_READ, EVENTS_WRITE))
    }

    /// Closes the connection.
    pub async fn close(mut self) {
        // The speaker may have gone already; there is nothing to do about an error here.
        let _ = self.stream.shutdown().await;
    }

    /// Sends `req`, then waits `timing.response` for its answer.
    async fn exchange(
        &mut self,
        req: Request,
        cseq: Option<u32>,
    ) -> Result<Response, AirPlayError> {
        let method = req.method.clone();
        let wait = self.timing.response;
        let work = async {
            let wire = req.encode();
            tap_rtsp("send", &wire);
            self.send(&wire).await?;
            self.wait_response(cseq).await
        };
        match tokio::time::timeout(wait, work).await {
            Ok(r) => r,
            Err(_) => Err(AirPlayError::Timeout(format!("response to {method}"))),
        }
    }

    /// Writes bytes, encrypted when the connection is paired.
    async fn send(&mut self, bytes: &[u8]) -> Result<(), AirPlayError> {
        let wire = match self.framed.as_mut() {
            Some(f) => f.seal(bytes),
            None => bytes.to_vec(),
        };
        self.stream.write_all(&wire).await.map_err(io_error)?;
        self.stream.flush().await.map_err(io_error)
    }

    /// Reads from the socket into `rbuf`, decrypting when paired.
    async fn read_more(&mut self) -> Result<(), AirPlayError> {
        let mut chunk = [0u8; READ_CHUNK];
        let n = self.stream.read(&mut chunk).await.map_err(io_error)?;
        if n == 0 {
            return Err(AirPlayError::Closed);
        }
        match self.framed.as_mut() {
            Some(f) => {
                f.push(&chunk[..n]);
                let plain = f.open_available().map_err(|_| {
                    AirPlayError::Protocol("a received block did not decrypt".into())
                })?;
                self.rbuf.extend_from_slice(&plain);
            }
            None => self.rbuf.extend_from_slice(&chunk[..n]),
        }
        Ok(())
    }

    /// Takes one whole message off the front of `rbuf`, if there is one.
    fn try_parse(&mut self) -> Result<Option<Incoming>, AirPlayError> {
        // Too short to tell a status line from a request line; a whole message is longer than this.
        if self.rbuf.len() < 5 {
            return Ok(None);
        }
        let bad = |e: RtspError| AirPlayError::Protocol(e.to_string());
        if self.rbuf.starts_with(b"RTSP/") || self.rbuf.starts_with(b"HTTP/") {
            let parsed = parse_response(&self.rbuf).map_err(bad)?;
            Ok(parsed.map(|(r, used)| {
                self.rbuf.drain(..used);
                Incoming::Response(r)
            }))
        } else {
            let parsed = parse_request(&self.rbuf).map_err(bad)?;
            Ok(parsed.map(|(r, used)| {
                self.rbuf.drain(..used);
                Incoming::Request(r)
            }))
        }
    }

    /// Waits for the response with this CSeq (any response when `cseq` is None: HTTP has no CSeq).
    /// A request from the speaker is answered 200 OK on the way.
    async fn wait_response(&mut self, cseq: Option<u32>) -> Result<Response, AirPlayError> {
        loop {
            while let Some(msg) = self.try_parse()? {
                match msg {
                    Incoming::Response(r) => {
                        let theirs = r.header("CSeq").and_then(|v| v.trim().parse::<u32>().ok());
                        if cseq.is_none() || theirs.is_none() || theirs == cseq {
                            tap_rtsp("recv", &r.encode());
                            return Ok(r);
                        }
                        tracing::debug!(status = r.status, "ignoring a response with another CSeq");
                    }
                    Incoming::Request(q) => {
                        tracing::debug!(method = %q.method, "answering a request from the speaker");
                        let mut reply = Response::new(&q.protocol, 200, "OK");
                        if let Some(c) = q.header("CSeq") {
                            reply = reply.with_header("CSeq", c);
                        }
                        let reply = reply.with_header("Content-Length", 0);
                        self.send(&reply.encode()).await?;
                    }
                }
            }
            self.read_more().await?;
        }
    }
}

/// Why one pairing try failed.
enum PairFail {
    /// Worth one more try with fresh randomness (D81).
    Retry(AirPlayError),
    /// Not worth another try.
    Fatal(AirPlayError),
}

impl From<AirPlayError> for PairFail {
    fn from(e: AirPlayError) -> Self {
        PairFail::Fatal(e)
    }
}

/// Maps a pairing error as §5.4 says; only a failed proof or an authentication error is retried.
fn pairing_fail(e: PairingError) -> PairFail {
    match e {
        PairingError::Refused(ErrorCode::Authentication) => PairFail::Retry(
            AirPlayError::PairingRefused(ErrorCode::Authentication.name().to_string()),
        ),
        PairingError::Refused(code) => {
            PairFail::Fatal(AirPlayError::PairingRefused(code.name().to_string()))
        }
        PairingError::BadProof => PairFail::Retry(AirPlayError::Pairing(
            "the speaker's proof did not match".into(),
        )),
        other => PairFail::Fatal(AirPlayError::Pairing(other.to_string())),
    }
}

/// 453 → Busy, other non-2xx → Status.
fn check_status(method: &str, resp: &Response) -> Result<(), AirPlayError> {
    match resp.status {
        200..=299 => Ok(()),
        453 => Err(AirPlayError::Busy),
        status => Err(AirPlayError::Status {
            method: method.to_string(),
            status,
        }),
    }
}

/// A closed peer is `Closed`; anything else is `Io`.
fn io_error(e: std::io::Error) -> AirPlayError {
    use std::io::ErrorKind::{BrokenPipe, ConnectionAborted, ConnectionReset, UnexpectedEof};
    match e.kind() {
        BrokenPipe | ConnectionAborted | ConnectionReset | UnexpectedEof => AirPlayError::Closed,
        _ => AirPlayError::Io(e.to_string()),
    }
}
