//! Serial API frames and the decoder that cuts a byte stream into tokens (card FR).

#![allow(unused_variables)] // bodies are `todo!()` until card FR

/// Start of a frame.
pub const SOF: u8 = 0x01;
/// The receiver accepted the frame.
pub const ACK: u8 = 0x06;
/// The receiver found a fault in the frame.
pub const NAK: u8 = 0x15;
/// The receiver is busy.
pub const CAN: u8 = 0x18;

/// A request (host to stick, or a callback) or a response.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FrameType {
    /// A request.
    Request,
    /// A response.
    Response,
}

/// One data frame.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Frame {
    /// Request or response.
    pub kind: FrameType,
    /// The Serial API function id.
    pub func: u8,
    /// Everything after the function id, before the checksum.
    pub payload: Vec<u8>,
}

impl Frame {
    /// A request frame.
    pub fn request(func: u8, payload: Vec<u8>) -> Self {
        todo!("card FR")
    }

    /// SOF, LEN, type, func, payload, checksum (0xFF XOR every byte from LEN to the payload's end).
    pub fn encode(&self) -> Vec<u8> {
        todo!("card FR")
    }
}

/// One thing found in the byte stream.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Token {
    /// A single ACK byte.
    Ack,
    /// A single NAK byte.
    Nak,
    /// A single CAN byte.
    Can,
    /// A whole, correct frame.
    Frame(Frame),
    /// A whole frame with a wrong checksum: answer NAK.
    BadChecksum,
}

/// Cuts the byte stream into tokens. Bytes that start nothing are skipped and counted.
#[derive(Default)]
pub struct Decoder {
    #[allow(dead_code)] // read once card FR fills the bodies
    buf: Vec<u8>,
    #[allow(dead_code)]
    skipped: u64,
}

impl Decoder {
    /// Adds bytes read from the stick.
    pub fn push(&mut self, bytes: &[u8]) {
        todo!("card FR")
    }

    /// The next whole token, if one is complete.
    pub fn next_token(&mut self) -> Option<Token> {
        todo!("card FR")
    }

    /// Whether a frame has started but not finished; the link drops it after 1,500 ms.
    pub fn has_partial(&self) -> bool {
        todo!("card FR")
    }

    /// Forgets a half-received frame.
    pub fn clear_partial(&mut self) {
        todo!("card FR")
    }

    /// How many stray bytes were skipped so far.
    pub fn skipped(&self) -> u64 {
        todo!("card FR")
    }
}
