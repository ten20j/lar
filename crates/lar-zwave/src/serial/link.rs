//! The link layer: one command in flight, ACK/NAK/CAN, retransmission and timeouts (D66, card LK).
//!
//! Sources for the numbers (facts only, no code copied):
//! - ACK within 1,600 ms: Z-Wave JS `packages/zwave-js/src/lib/driver/ZWaveOptions.ts`
//!   (`timeouts.ack`, default 1600).
//! - Response within 10 s: the same file (`timeouts.response`, default 10000).
//! - SendData callback within 65 s: the same file, `SAFE_MODE.timeouts.sendDataCallback` (65000).
//!   The ordinary Z-Wave JS default is 30 s; 65 s is the longest the stick itself may take with
//!   explorer frames, so Lar waits that long.
//! - 3 retransmissions: `Driver.ts` (`attempts.controller`, default 3, at most 3), and a CAN is
//!   tried again up to 3 times after a short wait.
//! - Wait of 100 ms + n x 1,000 ms before resend, and 1,500 ms for a partial frame: Silicon Labs
//!   Z-Wave Host API Specification / INS12350, "Frame flow" and "Frame timeouts". Z-Wave JS does
//!   not use these two numbers (it uses a 150 ms byte timeout); the specification is the source.
//! - A NAK at open: the specification's way to make the stick drop a half-received frame.

use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::{Notify, mpsc, oneshot};
use tokio::time::{Instant, sleep, sleep_until};
use tracing::{debug, trace, warn};

use crate::Error;
use crate::api;
use crate::serial::frame::{ACK, Decoder, Frame, FrameType, NAK, Token};

/// D66's numbers; `Default` gives them. Card LK confirms each against the specification.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Timings {
    /// How long the stick has to ACK a frame.
    pub ack: Duration,
    /// How long a half-received frame may wait for its rest.
    pub frame: Duration,
    /// How long a response may take.
    pub response: Duration,
    /// How long a SendData callback may take.
    pub callback: Duration,
    /// How many times a frame is sent again after a NAK, a CAN or no ACK.
    pub retries: u8,
}

impl Default for Timings {
    fn default() -> Self {
        Timings {
            ack: Duration::from_millis(1600),
            frame: Duration::from_millis(1500),
            response: Duration::from_secs(10),
            callback: Duration::from_secs(65),
            retries: 3,
        }
    }
}

/// What a request waits for after the ACK.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Expect {
    /// Nothing more. Later frames from the stick (pairing status) arrive on the unsolicited channel.
    AckOnly,
    /// One response frame.
    Response,
    /// A response, then a request frame with the same function whose first byte is `callback_id`.
    /// A response whose first byte is 0 means "not accepted": the reply comes back with no callback.
    ResponseThenCallback {
        /// The id given to SendData.
        callback_id: u8,
    },
}

/// What came back for a request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reply {
    /// The response frame, if one was expected.
    pub response: Option<Frame>,
    /// The callback frame, if one was expected and came.
    pub callback: Option<Frame>,
}

/// One queued request, as the task sees it.
struct Pending {
    frame: Frame,
    expect: Expect,
    reply: oneshot::Sender<Result<Reply, Error>>,
}

/// The task that owns the byte stream. Cheap to clone; requests queue and run one at a time.
#[derive(Clone)]
pub struct Link {
    tx: mpsc::Sender<Pending>,
    stop: Arc<Notify>,
}

/// How many unsolicited frames may wait for the reader before new ones are dropped.
const UNSOLICITED_QUEUE: usize = 256;

impl Link {
    /// Starts the task. Every request frame from the stick that answers no pending request
    /// arrives on the receiver.
    pub fn spawn<S>(stream: S, timings: Timings) -> (Link, mpsc::Receiver<Frame>)
    where
        S: AsyncRead + AsyncWrite + Send + 'static,
    {
        let (tx, rx) = mpsc::channel(16);
        let (unsol_tx, unsol_rx) = mpsc::channel(UNSOLICITED_QUEUE);
        let stop = Arc::new(Notify::new());
        let task = Task {
            io: Box::pin(stream),
            dec: Decoder::default(),
            timings,
            unsol: unsol_tx,
            stop: stop.clone(),
            partial_since: None,
        };
        tokio::spawn(task.run(rx));
        (Link { tx, stop }, unsol_rx)
    }

    /// Refuses a function not in `api::ALLOWED` without writing anything.
    pub async fn request(&self, frame: Frame, expect: Expect) -> Result<Reply, Error> {
        if !api::ALLOWED.contains(&frame.func) {
            return Err(Error::Rejected("a function the driver may not send"));
        }
        let (reply, rx) = oneshot::channel();
        self.tx
            .send(Pending {
                frame,
                expect,
                reply,
            })
            .await
            .map_err(|_| Error::Closed)?;
        rx.await.map_err(|_| Error::Closed)?
    }

    /// Stops the task; pending requests get `Closed` and the receiver ends.
    pub async fn close(&self) {
        // `notify_one` keeps a permit, so the stop is not lost if the task is between waits.
        self.stop.notify_one();
        self.tx.closed().await;
    }
}

struct Task<S> {
    io: Pin<Box<S>>,
    dec: Decoder,
    timings: Timings,
    unsol: mpsc::Sender<Frame>,
    stop: Arc<Notify>,
    /// When the frame now half-received began.
    partial_since: Option<Instant>,
}

impl<S: AsyncRead + AsyncWrite + Send + 'static> Task<S> {
    async fn run(mut self, mut rx: mpsc::Receiver<Pending>) {
        // The first byte is a NAK: it makes the stick drop anything it half-received.
        let mut result = self.write(&[NAK]).await;
        while result.is_ok() {
            result = self.idle_step(&mut rx).await;
        }
        // Closed: answer everything still waiting.
        rx.close();
        while let Some(p) = rx.recv().await {
            let _ = p.reply.send(Err(Error::Closed));
        }
    }

    /// Handles what arrives while no request runs, or starts the next request.
    async fn idle_step(&mut self, rx: &mut mpsc::Receiver<Pending>) -> Result<(), Error> {
        while let Some(token) = self.take_token().await? {
            if let Token::Frame(f) = token {
                self.unsolicited(f);
            }
        }
        tokio::select! {
            p = rx.recv() => match p {
                None => Err(Error::Closed),
                Some(p) => {
                    if p.reply.is_closed() {
                        return Ok(()); // the caller gave up while it waited in the queue
                    }
                    let out = self.execute(&p.frame, p.expect).await;
                    let stop = matches!(out, Err(Error::Closed));
                    let _ = p.reply.send(out);
                    if stop { Err(Error::Closed) } else { Ok(()) }
                }
            },
            r = self.fill(None) => r,
        }
    }

    /// Writes bytes, giving up if the link is closed meanwhile.
    async fn write(&mut self, bytes: &[u8]) -> Result<(), Error> {
        let io = &mut self.io;
        let stop = &self.stop;
        tokio::select! {
            r = async { io.write_all(bytes).await?; io.flush().await } => {
                r.map_err(|e| {
                    debug!("write to the stick failed: {e}");
                    Error::Closed
                })
            }
            _ = stop.notified() => Err(Error::Closed),
        }
    }

    /// Reads more bytes (cancel safe). Also ends a partial frame that waited too long.
    /// Returns `Ok` when bytes arrived, the partial frame was dropped, or `deadline` passed.
    async fn fill(&mut self, deadline: Option<Instant>) -> Result<(), Error> {
        if self.dec.has_partial() {
            self.partial_since.get_or_insert_with(Instant::now);
        } else {
            self.partial_since = None;
        }
        let partial_at = self.partial_since.map(|t| t + self.timings.frame);
        let mut buf = [0u8; 256];
        let io = &mut self.io;
        let stop = &self.stop;
        tokio::select! {
            r = io.read(&mut buf) => match r {
                Ok(0) => Err(Error::Closed),
                Ok(n) => {
                    self.dec.push(&buf[..n]);
                    Ok(())
                }
                Err(e) => {
                    debug!("read from the stick failed: {e}");
                    Err(Error::Closed)
                }
            },
            _ = stop.notified() => Err(Error::Closed),
            _ = async { sleep_until(deadline.unwrap_or_else(Instant::now)).await }, if deadline.is_some() => Ok(()),
            _ = async { sleep_until(partial_at.unwrap_or_else(Instant::now)).await }, if partial_at.is_some() => {
                debug!("dropped a half-received frame after {:?}", self.timings.frame);
                self.dec.clear_partial();
                self.partial_since = None;
                Ok(())
            }
        }
    }

    /// The next whole token already buffered. ACKs a good frame and NAKs a bad one at once.
    async fn take_token(&mut self) -> Result<Option<Token>, Error> {
        let token = self.dec.next_token();
        if token.is_some() {
            // A new frame may have started right behind this token.
            self.partial_since = None;
        }
        match &token {
            Some(Token::Frame(_)) => self.write(&[ACK]).await?,
            Some(Token::BadChecksum) => {
                debug!("bad checksum from the stick; sent NAK");
                self.write(&[NAK]).await?;
            }
            _ => {}
        }
        Ok(token)
    }

    /// Waits for the next token or `deadline` (`None` result).
    async fn next_token(&mut self, deadline: Instant) -> Result<Option<Token>, Error> {
        loop {
            if let Some(t) = self.take_token().await? {
                return Ok(Some(t));
            }
            if Instant::now() >= deadline {
                return Ok(None);
            }
            self.fill(Some(deadline)).await?;
        }
    }

    /// Passes a request frame that answers nothing to the reader of the unsolicited channel.
    fn unsolicited(&self, f: Frame) {
        if f.kind != FrameType::Request {
            debug!(
                "dropped a response (function {:#04x}) nobody waits for",
                f.func
            );
            return;
        }
        if let Err(mpsc::error::TrySendError::Full(f)) = self.unsol.try_send(f) {
            warn!(
                "dropped an unsolicited frame (function {:#04x}): queue full",
                f.func
            );
        }
    }

    async fn execute(&mut self, frame: &Frame, expect: Expect) -> Result<Reply, Error> {
        let bytes = frame.encode();
        let t = self.timings;
        let mut attempt: u32 = 0;
        loop {
            trace!("sending function {:#04x}, try {}", frame.func, attempt + 1);
            self.write(&bytes).await?;
            let deadline = Instant::now() + t.ack;
            let failure = loop {
                match self.next_token(deadline).await? {
                    Some(Token::Ack) => break None,
                    Some(Token::Nak) => break Some(Error::Rejected("a frame (NAK)")),
                    Some(Token::Can) => break Some(Error::Rejected("a frame (CAN)")),
                    Some(Token::Frame(f)) => self.unsolicited(f),
                    Some(Token::BadChecksum) => {}
                    None => break Some(Error::Timeout("ack")),
                }
            };
            let Some(err) = failure else { break };
            if attempt >= u32::from(t.retries) {
                return Err(err);
            }
            debug!("function {:#04x} failed ({err}); sending again", frame.func);
            sleep(Duration::from_millis(100 + 1000 * u64::from(attempt))).await;
            attempt += 1;
        }
        match expect {
            Expect::AckOnly => Ok(Reply {
                response: None,
                callback: None,
            }),
            Expect::Response => {
                let response = self.wait_response(frame.func, false).await?;
                Ok(Reply {
                    response: Some(response),
                    callback: None,
                })
            }
            Expect::ResponseThenCallback { callback_id } => {
                let response = self.wait_response(frame.func, true).await?;
                if response.payload.first() == Some(&0) {
                    return Ok(Reply {
                        response: Some(response),
                        callback: None,
                    });
                }
                let callback = self.wait_callback(frame.func, callback_id).await?;
                Ok(Reply {
                    response: Some(response),
                    callback: Some(callback),
                })
            }
        }
    }

    async fn wait_response(&mut self, func: u8, drop_same_func: bool) -> Result<Frame, Error> {
        let deadline = Instant::now() + self.timings.response;
        loop {
            match self.next_token(deadline).await? {
                None => return Err(Error::Timeout("response")),
                Some(Token::Frame(f)) => {
                    if f.kind == FrameType::Response && f.func == func {
                        return Ok(f);
                    } else if drop_same_func && f.func == func {
                        debug!("dropped a stale frame for function {func:#04x}");
                    } else {
                        self.unsolicited(f);
                    }
                }
                Some(_) => {}
            }
        }
    }

    async fn wait_callback(&mut self, func: u8, callback_id: u8) -> Result<Frame, Error> {
        let deadline = Instant::now() + self.timings.callback;
        loop {
            match self.next_token(deadline).await? {
                None => return Err(Error::Timeout("callback")),
                Some(Token::Frame(f)) => {
                    if f.kind == FrameType::Request && f.func == func {
                        if f.payload.first() == Some(&callback_id) {
                            return Ok(f);
                        }
                        debug!("dropped a callback with another id for function {func:#04x}");
                    } else {
                        self.unsolicited(f);
                    }
                }
                Some(_) => {}
            }
        }
    }
}
