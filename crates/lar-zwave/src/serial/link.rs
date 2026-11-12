//! The link layer: one command in flight, ACK/NAK/CAN, retransmission and timeouts (D66, card LK).

#![allow(unused_variables)] // bodies are `todo!()` until card LK

use std::time::Duration;

use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::{mpsc, oneshot};

use crate::Error;
use crate::serial::frame::Frame;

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
#[allow(dead_code)] // read once card LK fills the bodies
struct Pending {
    frame: Frame,
    expect: Expect,
    reply: oneshot::Sender<Result<Reply, Error>>,
}

/// The task that owns the byte stream. Cheap to clone; requests queue and run one at a time.
#[derive(Clone)]
pub struct Link {
    #[allow(dead_code)] // read once card LK fills the bodies
    tx: mpsc::Sender<Pending>,
}

impl Link {
    /// Starts the task. Every request frame from the stick that answers no pending request
    /// arrives on the receiver.
    pub fn spawn<S>(stream: S, timings: Timings) -> (Link, mpsc::Receiver<Frame>)
    where
        S: AsyncRead + AsyncWrite + Send + 'static,
    {
        todo!("card LK")
    }

    /// Refuses a function not in `api::ALLOWED` without writing anything.
    pub async fn request(&self, frame: Frame, expect: Expect) -> Result<Reply, Error> {
        todo!("card LK")
    }

    /// Stops the task; pending requests get `Closed` and the receiver ends.
    pub async fn close(&self) {
        todo!("card LK")
    }
}
