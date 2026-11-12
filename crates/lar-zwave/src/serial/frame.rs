//! Serial API frames and the decoder that cuts a byte stream into tokens (card FR).
//!
//! Wire format (Silicon Labs Z-Wave Host API Specification, "Frame Format"; also Z-Wave JS
//! `packages/serial/src/message/Message.ts`, `serialize`/`parse`):
//! `SOF, LEN, TYPE, FUNC, payload..., CHECKSUM`. LEN counts every byte from TYPE to the checksum
//! (so `payload.len() + 3`). TYPE is 0 for a request and 1 for a response. CHECKSUM is `0xFF`
//! XOR every byte from LEN to the last payload byte.

/// Start of a frame.
pub const SOF: u8 = 0x01;
/// The receiver accepted the frame.
pub const ACK: u8 = 0x06;
/// The receiver found a fault in the frame.
pub const NAK: u8 = 0x15;
/// The receiver is busy.
pub const CAN: u8 = 0x18;

/// TYPE byte of a request frame.
const TYPE_REQUEST: u8 = 0x00;
/// TYPE byte of a response frame.
const TYPE_RESPONSE: u8 = 0x01;
/// The most payload bytes one frame holds: LEN (255) minus TYPE, FUNC and the checksum.
pub const MAX_PAYLOAD: usize = 252;

/// `0xFF` XOR every byte (the caller passes LEN through the last payload byte).
fn checksum(bytes: &[u8]) -> u8 {
    bytes.iter().fold(0xFF, |acc, b| acc ^ b)
}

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
        Frame {
            kind: FrameType::Request,
            func,
            payload,
        }
    }

    /// SOF, LEN, type, func, payload, checksum (0xFF XOR every byte from LEN to the payload's end).
    ///
    /// LEN is one byte, so a payload longer than [`MAX_PAYLOAD`] is cut. No caller gets near it
    /// (the longest frame Lar sends is a SendData of about 50 bytes); cutting beats panicking.
    pub fn encode(&self) -> Vec<u8> {
        let payload = &self.payload[..self.payload.len().min(MAX_PAYLOAD)];
        let len = (payload.len() + 3) as u8; // at most 255 by the cut above
        let kind = match self.kind {
            FrameType::Request => TYPE_REQUEST,
            FrameType::Response => TYPE_RESPONSE,
        };
        let mut out = Vec::with_capacity(payload.len() + 5);
        out.push(SOF);
        out.push(len);
        out.push(kind);
        out.push(self.func);
        out.extend_from_slice(payload);
        out.push(checksum(&out[1..]));
        out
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
    buf: Vec<u8>,
    skipped: u64,
}

impl Decoder {
    /// Adds bytes read from the stick.
    pub fn push(&mut self, bytes: &[u8]) {
        self.buf.extend_from_slice(bytes);
    }

    /// The next whole token, if one is complete.
    pub fn next_token(&mut self) -> Option<Token> {
        loop {
            let first = *self.buf.first()?;
            match first {
                ACK | NAK | CAN => {
                    self.buf.remove(0);
                    return Some(match first {
                        ACK => Token::Ack,
                        NAK => Token::Nak,
                        _ => Token::Can,
                    });
                }
                SOF => {}
                _ => {
                    // Not the start of anything: drop it and look at the next byte.
                    self.buf.remove(0);
                    self.skipped += 1;
                    continue;
                }
            }
            let len = usize::from(*self.buf.get(1)?);
            if len < 3 {
                // TYPE, FUNC and the checksum are the least a frame holds. This SOF was noise.
                self.buf.remove(0);
                self.skipped += 1;
                continue;
            }
            let total = len + 2; // SOF, LEN, then LEN more bytes
            if self.buf.len() < total {
                return None;
            }
            let raw: Vec<u8> = self.buf.drain(..total).collect();
            if checksum(&raw[1..total - 1]) != raw[total - 1] {
                return Some(Token::BadChecksum);
            }
            let kind = match raw[2] {
                TYPE_REQUEST => FrameType::Request,
                TYPE_RESPONSE => FrameType::Response,
                _ => {
                    // A good checksum on an impossible type: treat the SOF as noise and
                    // look again at the bytes after it.
                    let mut rest = raw;
                    rest.remove(0);
                    self.skipped += 1;
                    rest.extend_from_slice(&self.buf);
                    self.buf = rest;
                    continue;
                }
            };
            return Some(Token::Frame(Frame {
                kind,
                func: raw[3],
                payload: raw[4..total - 1].to_vec(),
            }));
        }
    }

    /// Whether a frame has started but not finished; the link drops it after 1,500 ms.
    pub fn has_partial(&self) -> bool {
        if self.buf.first() != Some(&SOF) {
            return false;
        }
        match self.buf.get(1) {
            None => true,
            Some(&len) => usize::from(len) >= 3 && self.buf.len() < usize::from(len) + 2,
        }
    }

    /// Forgets a half-received frame.
    pub fn clear_partial(&mut self) {
        if self.has_partial() {
            self.buf.clear();
        }
    }

    /// How many stray bytes were skipped so far.
    pub fn skipped(&self) -> u64 {
        self.skipped
    }
}
