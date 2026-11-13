//! One RTSP/HTTP connection to a speaker, with transient pairing and encryption.
//! Card CN writes the bodies.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use lar_hap::SessionKey;
use lar_hap::cipher::FramedSession;
use lar_hap::kdf::KeyPair;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::TcpStream;

use crate::rtsp::{Request, Response};
use crate::{AirPlayError, Random, plist};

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
        let _ = rng;
        todo!("card CN")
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
#[allow(dead_code)] // the fields are read by the bodies of card CN
pub struct Connection<S = TcpStream> {
    stream: S,
    framed: Option<FramedSession>,
    cseq: u32,
    ids: SenderIds,
    timing: ConnTiming,
    local: SocketAddr,
    peer: SocketAddr,
    key: Option<SessionKey>,
}

impl Connection<TcpStream> {
    /// Connects over TCP, within `timing.connect`.
    pub async fn connect(
        addr: SocketAddr,
        ids: SenderIds,
        timing: ConnTiming,
    ) -> Result<Self, AirPlayError> {
        let _ = (addr, ids, timing);
        todo!("card CN")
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
        }
    }

    /// Transient pair-setup (§2.2 step 3), then every byte both ways is encrypted with the Control keys.
    /// The SRP math runs on spawn_blocking. Retried once with fresh randomness after BadProof or
    /// Refused(Authentication) (D81).
    pub async fn pair_transient(&mut self, rng: Arc<dyn Random>) -> Result<(), AirPlayError> {
        let _ = rng;
        todo!("card CN")
    }

    /// Adds CSeq, User-Agent, DACP-ID, Active-Remote and Client-Instance, then waits for the response with the
    /// same CSeq. A request from the speaker in between is answered 200 OK. 453 → Busy; another non-2xx → Status.
    pub async fn request(&mut self, req: Request) -> Result<Response, AirPlayError> {
        let _ = req;
        todo!("card CN")
    }

    /// GET /info, plain or encrypted, whichever the connection is at.
    pub async fn info(&mut self) -> Result<plist::Value, AirPlayError> {
        todo!("card CN")
    }

    /// rtsp://<local IP>/<session id>
    pub fn uri(&self) -> String {
        todo!("card CN")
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
        todo!("card CN")
    }

    /// Closes the connection.
    pub async fn close(self) {
        todo!("card CN")
    }
}
