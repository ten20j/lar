//! The fake stick's engine: an independent frame codec and the Serial API conversation.
//!
//! Sources (facts only, no code copied):
//! - Silicon Labs, Z-Wave Host API Specification (the Serial API): frame layout
//!   `SOF LEN TYPE FUNC PAYLOAD CHECKSUM`, `LEN` counts the bytes after it, the checksum is 0xFF
//!   XOR every byte from `LEN` to the payload's end; ACK 0x06, NAK 0x15, CAN 0x18; the ACK
//!   timeout of 1,600 ms; up to 3 retransmissions, waiting 100 ms + n x 1,000 ms.
//! - Z-Wave JS, `packages/serial/src/serialapi/` (MIT): payload layouts of GetSerialApiInitData,
//!   SerialAPISetup (`capability/SerialAPISetupMessages.ts`), GetNodeProtocolInfo, the NVM
//!   operations (`nvm/NVMOperationsMessages.ts`: command byte, then length and 16-bit offset; the
//!   reply is status, length, offset or size, data), AddNodeToNetwork and RemoveNodeFromNetwork
//!   (`network-mgmt/`: mode byte with flags 0x80 high power and 0x40 network wide, callback id,
//!   status codes 1 ready, 2 node found, 3 adding or removing a slave, 5 protocol done, 6 done,
//!   7 failed).

use std::collections::VecDeque;
use std::io;
use std::sync::Arc;
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::{mpsc, oneshot};
use tokio::time::{Instant, sleep, timeout_at};

use crate::{Fault, Inner};

const SOF: u8 = 0x01;
const ACK: u8 = 0x06;
const NAK: u8 = 0x15;
const CAN: u8 = 0x18;
const REQUEST: u8 = 0x00;
const RESPONSE: u8 = 0x01;

/// Spec: the sender waits 1,600 ms for the ACK.
const ACK_TIMEOUT: Duration = Duration::from_millis(1600);
/// Spec: at most 3 retransmissions.
const MAX_RETRANSMISSIONS: u32 = 3;
/// How long the fake stick takes before a SendData callback.
const CALLBACK_DELAY: Duration = Duration::from_millis(10);

/// Encodes one frame. The payload is cut at 252 bytes, the most a one-byte `LEN` allows.
pub(crate) fn encode(kind: u8, func: u8, payload: &[u8]) -> Vec<u8> {
    let payload = &payload[..payload.len().min(252)];
    let len = u8::try_from(payload.len() + 3).unwrap_or(u8::MAX);
    let mut out = vec![SOF, len, kind, func];
    out.extend_from_slice(payload);
    let sum = out[1..].iter().fold(0xFF, |a, b| a ^ b);
    out.push(sum);
    out
}

/// One thing cut from the byte stream.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Token {
    Ack,
    Nak,
    Can,
    Frame(HostFrame),
    BadChecksum,
}

/// A whole frame with a good checksum.
#[derive(Debug, PartialEq, Eq, Clone)]
pub(crate) struct HostFrame {
    pub kind: u8,
    pub func: u8,
    pub payload: Vec<u8>,
}

/// Cuts a byte stream into tokens. Bytes that start nothing are skipped.
#[derive(Default)]
pub(crate) struct Decoder {
    buf: Vec<u8>,
}

impl Decoder {
    pub(crate) fn push(&mut self, bytes: &[u8]) {
        self.buf.extend_from_slice(bytes);
    }

    pub(crate) fn next_token(&mut self) -> Option<Token> {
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
                SOF => {
                    let len = usize::from(*self.buf.get(1)?);
                    if len < 3 {
                        // Too short to hold type, function and checksum: not a frame.
                        self.buf.remove(0);
                        continue;
                    }
                    let total = len + 2;
                    if self.buf.len() < total {
                        return None;
                    }
                    let raw: Vec<u8> = self.buf.drain(..total).collect();
                    let sum = raw[1..total - 1].iter().fold(0xFF, |a, b| a ^ b);
                    if sum != raw[total - 1] {
                        return Some(Token::BadChecksum);
                    }
                    return Some(Token::Frame(HostFrame {
                        kind: raw[2],
                        func: raw[3],
                        payload: raw[4..total - 1].to_vec(),
                    }));
                }
                _ => {
                    self.buf.remove(0);
                }
            }
        }
    }
}

/// What the public handle asks the engine to do.
pub(crate) enum Cmd {
    /// A node reports to the controller; `done` fires once the host ACKed (or we gave up).
    Inject {
        from: u8,
        payload: Vec<u8>,
        bridge: bool,
        done: oneshot::Sender<()>,
    },
    /// The shared state changed (`arm_join`, `arm_leave`): see if a pairing can go on.
    Wake,
    /// Stop and drop the stream.
    Close,
}

/// Where the pairing or removal conversation stands.
enum Learn {
    Idle,
    Add { cb: u8, joined: Option<u8> },
    Remove { cb: u8, removed: Option<u8> },
}

enum AckResult {
    Acked,
    Retry,
}

struct Engine<IO> {
    io: IO,
    inner: Arc<Inner>,
    dec: Decoder,
    /// Host requests that arrived (and were ACKed) while we waited for an ACK.
    pending: VecDeque<HostFrame>,
    learn: Learn,
}

/// Runs the fake stick on `io` until `Cmd::Close` or the stream ends.
pub(crate) async fn run<IO>(io: IO, inner: Arc<Inner>, mut rx: mpsc::UnboundedReceiver<Cmd>)
where
    IO: AsyncRead + AsyncWrite + Unpin,
{
    let mut eng = Engine {
        io,
        inner,
        dec: Decoder::default(),
        pending: VecDeque::new(),
        learn: Learn::Idle,
    };
    // An I/O error means the host went away; there is nobody left to tell.
    let _ = eng.main_loop(&mut rx).await;
}

impl<IO> Engine<IO>
where
    IO: AsyncRead + AsyncWrite + Unpin,
{
    async fn main_loop(&mut self, rx: &mut mpsc::UnboundedReceiver<Cmd>) -> io::Result<()> {
        let mut buf = [0u8; 512];
        loop {
            if let Some(frame) = self.pending.pop_front() {
                self.handle(frame).await?;
                continue;
            }
            if let Some(tok) = self.dec.next_token() {
                match tok {
                    Token::Frame(f) => self.accept(f).await?,
                    Token::BadChecksum => self.write(&[NAK]).await?,
                    // A stray ACK, NAK or CAN: nothing is waiting for it.
                    Token::Ack | Token::Nak | Token::Can => {}
                }
                continue;
            }
            tokio::select! {
                read = self.io.read(&mut buf) => match read? {
                    0 => return Ok(()),
                    n => self.dec.push(&buf[..n]),
                },
                cmd = rx.recv() => match cmd {
                    None | Some(Cmd::Close) => return Ok(()),
                    Some(Cmd::Wake) => self.learn_progress().await?,
                    Some(Cmd::Inject { from, payload, bridge, done }) => {
                        self.deliver(from, &payload, bridge).await?;
                        let _ = done.send(());
                    }
                },
            }
        }
    }

    async fn write(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.io.write_all(bytes).await?;
        self.io.flush().await
    }

    /// Applies the receive-side faults, then ACKs a good host frame and queues requests.
    async fn accept(&mut self, frame: HostFrame) -> io::Result<()> {
        if self
            .inner
            .take_fault(|f| *f == Fault::DropNextAck)
            .is_some()
        {
            return Ok(()); // as if the frame never arrived: the host must send it again
        }
        if self.inner.take_fault(|f| *f == Fault::NakNext).is_some() {
            return self.write(&[NAK]).await;
        }
        if self.inner.take_fault(|f| *f == Fault::CanNext).is_some() {
            return self.write(&[CAN]).await;
        }
        self.write(&[ACK]).await?;
        if frame.kind == REQUEST {
            self.pending.push_back(frame);
        }
        Ok(())
    }

    /// Sends one frame and waits for the host's ACK, resending as the specification says.
    async fn send(&mut self, kind: u8, func: u8, payload: &[u8]) -> io::Result<()> {
        let mut corrupt = self
            .inner
            .take_fault(|f| *f == Fault::CorruptNextChecksum)
            .is_some();
        for attempt in 0..=MAX_RETRANSMISSIONS {
            if attempt > 0 {
                sleep(Duration::from_millis(100 + u64::from(attempt) * 1000)).await;
            }
            let mut bytes = encode(kind, func, payload);
            if corrupt {
                corrupt = false; // one-shot: the resend is clean
                if let Some(last) = bytes.last_mut() {
                    *last ^= 0xFF;
                }
            }
            self.write(&bytes).await?;
            if let AckResult::Acked = self.wait_ack().await? {
                return Ok(());
            }
        }
        tracing::warn!(func, "the host never ACKed; giving up on a frame");
        Ok(())
    }

    async fn wait_ack(&mut self) -> io::Result<AckResult> {
        let deadline = Instant::now() + ACK_TIMEOUT;
        let mut buf = [0u8; 512];
        loop {
            while let Some(tok) = self.dec.next_token() {
                match tok {
                    Token::Ack => return Ok(AckResult::Acked),
                    Token::Nak | Token::Can => return Ok(AckResult::Retry),
                    Token::Frame(f) => self.accept(f).await?,
                    Token::BadChecksum => self.write(&[NAK]).await?,
                }
            }
            match timeout_at(deadline, self.io.read(&mut buf)).await {
                Err(_elapsed) => return Ok(AckResult::Retry),
                Ok(Ok(0)) => return Err(io::ErrorKind::UnexpectedEof.into()),
                Ok(Err(e)) => return Err(e),
                Ok(Ok(n)) => self.dec.push(&buf[..n]),
            }
        }
    }

    async fn response(&mut self, func: u8, payload: &[u8]) -> io::Result<()> {
        self.send(RESPONSE, func, payload).await
    }

    async fn request(&mut self, func: u8, payload: &[u8]) -> io::Result<()> {
        self.send(REQUEST, func, payload).await
    }

    /// A node sends `payload` to the controller as function 0x04 or 0xA8.
    async fn deliver(&mut self, from: u8, payload: &[u8], bridge: bool) -> io::Result<()> {
        let payload = &payload[..payload.len().min(200)];
        let len = u8::try_from(payload.len()).unwrap_or(u8::MAX);
        let mut out = Vec::new();
        if bridge {
            // Z-Wave JS BridgeApplicationCommandRequest: status, destination, source, length,
            // command, multicast count (0), RSSI.
            let own = self.inner.state().own_node;
            out.extend_from_slice(&[0x00, own, from, len]);
            out.extend_from_slice(payload);
            out.extend_from_slice(&[0x00, 0xC4]);
            self.request(0xA8, &out).await
        } else {
            // ApplicationCommandHandler: status, source, length, command.
            out.extend_from_slice(&[0x00, from, len]);
            out.extend_from_slice(payload);
            self.request(0x04, &out).await
        }
    }

    async fn handle(&mut self, frame: HostFrame) -> io::Result<()> {
        self.inner.record_function(frame.func);
        if let Some(Fault::SlowNextResponse(d)) = self
            .inner
            .take_fault(|f| matches!(f, Fault::SlowNextResponse(_)))
        {
            sleep(d).await;
        }
        let p = &frame.payload;
        match frame.func {
            // GetSerialApiCapabilities
            0x07 => {
                let mut out = vec![7, 21, 0x00, 0x00, 0x00, 0x04, 0x00, 0x04];
                let mut mask = [0u8; 32];
                let ext = self.inner.state().config.supports_nvm_ext;
                let mut funcs = vec![
                    0x02u8, 0x05, 0x07, 0x0B, 0x10, 0x13, 0x15, 0x20, 0x2E, 0x41, 0x4A, 0x4B,
                ];
                if ext {
                    funcs.push(0x3D);
                }
                for func in funcs {
                    let bit = usize::from(func) - 1;
                    mask[bit / 8] |= 1 << (bit % 8);
                }
                out.extend_from_slice(&mask);
                self.response(0x07, &out).await
            }
            // GetVersion: 12 text bytes, null padded, then the library type (1 = static controller).
            0x15 => {
                let lib = self.inner.state().config.library.clone();
                let mut out = [0u8; 13];
                for (slot, b) in out[..11].iter_mut().zip(lib.bytes()) {
                    *slot = b;
                }
                out[12] = 0x01;
                self.response(0x15, &out).await
            }
            // MemoryGetId: home id (big endian), node id.
            0x20 => {
                let (home, own) = {
                    let s = self.inner.state();
                    (s.config.home_id, s.own_node)
                };
                let mut out = home.to_be_bytes().to_vec();
                out.push(own);
                self.response(0x20, &out).await
            }
            // GetControllerCapabilities: SIS present, was real primary, SUC.
            0x05 => self.response(0x05, &[0x1C]).await,
            // GetSerialApiInitData: API version, capabilities (static update controller), a
            // 29-byte node bitmask, chip type and version.
            0x02 => {
                let (ids, chip) = {
                    let s = self.inner.state();
                    let mut ids: Vec<u8> = s.nodes.iter().map(|n| n.id).collect();
                    ids.push(s.own_node);
                    (ids, s.config.chip)
                };
                let mut out = vec![0x08, 0x08, 29];
                let mut mask = [0u8; 29];
                for id in ids.into_iter().filter(|id| (1..=232).contains(id)) {
                    let bit = usize::from(id) - 1;
                    mask[bit / 8] |= 1 << (bit % 8);
                }
                out.extend_from_slice(&mask);
                out.extend_from_slice(&[chip.0, chip.1]);
                self.response(0x02, &out).await
            }
            // GetNodeProtocolInfo: three capability bytes, basic, generic, specific class.
            0x41 => {
                let id = p.first().copied().unwrap_or(0);
                let node = self
                    .inner
                    .state()
                    .nodes
                    .iter()
                    .find(|n| n.id == id)
                    .cloned();
                let out = match node {
                    Some(n) => vec![
                        if n.listening { 0xD3 } else { 0x53 },
                        // Bit 2: a specific device class follows (Z-Wave JS
                        // `GetNodeProtocolInfoMessages.ts`, `hasSpecificDeviceClass`).
                        0x04,
                        0x00,
                        0x04,
                        n.generic,
                        n.specific,
                    ],
                    None => vec![0; 6], // all zeros: the node does not exist
                };
                self.response(0x41, &out).await
            }
            // SerialAPISetup
            0x0B => {
                let out = self.setup(p);
                self.response(0x0B, &out).await
            }
            // SetRFReceiveMode
            0x10 => {
                self.inner.state().rf_on = p.first().is_some_and(|b| *b != 0);
                self.response(0x10, &[1]).await
            }
            // NVM Backup/Restore
            0x2E => {
                let out = self.nvm(p);
                self.response(0x2E, &out).await
            }
            // Extended NVM Backup/Restore (only if the stick has it)
            0x3D if self.inner.state().config.supports_nvm_ext => {
                let out = self.nvm_ext(p);
                self.response(0x3D, &out).await
            }
            0x13 => self.send_data(p).await,
            0x4A => self.add_node(p).await,
            0x4B => self.remove_node(p).await,
            // Unknown function: already ACKed and recorded, no answer.
            _ => Ok(()),
        }
    }

    /// Serial API Setup: Z-Wave JS `SerialAPISetupMessages.ts`. Commands are single bits in the
    /// short form of GetSupportedCommands; replies start with the command byte.
    fn setup(&self, p: &[u8]) -> Vec<u8> {
        let cmd = p.first().copied().unwrap_or(0);
        let mut s = self.inner.state();
        let id_setup = s.config.supports_node_id_setup;
        match cmd {
            0x01 => {
                let mut mask = 0x01 | 0x20 | 0x40;
                if id_setup {
                    mask |= 0x80;
                }
                vec![0x01, mask]
            }
            0x20 => vec![0x20, 0x01], // GetRFRegion: 1 = United States
            0x40 => vec![0x40, 0x01], // SetRFRegion: success
            0x80 if id_setup => {
                match p.get(1) {
                    Some(1) => s.id_bits = 8,
                    Some(2) => s.id_bits = 16,
                    _ => return vec![0x80, 0x00],
                }
                vec![0x80, 0x01]
            }
            other => vec![0x00, other], // unsupported command
        }
    }

    /// NVM operations: Open (0) gives the size, Read (1) a chunk, Close (3) ends. Status 0xFF is
    /// "end of file" and comes with the last chunk.
    fn nvm(&self, p: &[u8]) -> Vec<u8> {
        let s = self.inner.state();
        let nvm = &s.config.nvm;
        let size = u16::try_from(nvm.len()).unwrap_or(u16::MAX);
        match p.first() {
            Some(0) => vec![0x00, 0x00, (size >> 8) as u8, size as u8],
            Some(1) if p.len() >= 4 => {
                let want = usize::from(p[1]);
                let off = usize::from(u16::from_be_bytes([p[2], p[3]]));
                let start = off.min(nvm.len());
                let end = (start + want).min(nvm.len());
                let status = if off + want >= nvm.len() { 0xFF } else { 0x00 };
                let mut out = vec![status, u8::try_from(end - start).unwrap_or(u8::MAX)];
                out.extend_from_slice(&p[2..4]);
                out.extend_from_slice(&nvm[start..end]);
                out
            }
            Some(3) => vec![0x00, 0x00, 0x00, 0x00],
            _ => vec![0x01, 0x00, 0x00, 0x00], // error: no write, no unknown commands
        }
    }

    /// Extended NVM operations (Z-Wave JS `nvm/ExtendedNVMOperationsMessages.ts`): the same
    /// sub-commands, with a 32-bit big-endian offset. Replies are status, data length, offset
    /// or size (32 bits), then data; Open's data is a bitmask of the sub-commands supported
    /// (bit n = sub-command n: Open, Read and Close).
    fn nvm_ext(&self, p: &[u8]) -> Vec<u8> {
        let s = self.inner.state();
        let nvm = &s.config.nvm;
        let size = u32::try_from(nvm.len()).unwrap_or(u32::MAX);
        match p.first() {
            Some(0) => {
                let mut out = vec![0x00, 0x01];
                out.extend_from_slice(&size.to_be_bytes());
                out.push(0b0000_1011);
                out
            }
            Some(1) if p.len() >= 6 => {
                let want = usize::from(p[1]);
                let off = u32::from_be_bytes([p[2], p[3], p[4], p[5]]);
                let off_us = usize::try_from(off).unwrap_or(usize::MAX);
                let start = off_us.min(nvm.len());
                let end = start.saturating_add(want).min(nvm.len());
                let status = if off_us.saturating_add(want) >= nvm.len() {
                    0xFF
                } else {
                    0x00
                };
                let mut out = vec![status, u8::try_from(end - start).unwrap_or(u8::MAX)];
                out.extend_from_slice(&off.to_be_bytes());
                out.extend_from_slice(&nvm[start..end]);
                out
            }
            Some(3) => vec![0x00, 0x00, 0, 0, 0, 0],
            // 4: sub-command not supported (no write)
            _ => vec![0x04, 0x00, 0, 0, 0, 0],
        }
    }

    /// SendData: request is node, length, data, tx options, callback id.
    async fn send_data(&mut self, p: &[u8]) -> io::Result<()> {
        let parsed = (|| {
            let node = *p.first()?;
            let len = usize::from(*p.get(1)?);
            let data = p.get(2..2 + len)?.to_vec();
            let cb = *p.get(2 + len + 1)?;
            Some((node, data, cb))
        })();
        let Some((node, data, cb)) = parsed else {
            return self.response(0x13, &[0]).await;
        };
        self.inner.record_sent(node, data.clone());
        if self
            .inner
            .take_fault(|f| *f == Fault::RejectNextSendData)
            .is_some()
        {
            return self.response(0x13, &[0]).await;
        }
        self.response(0x13, &[1]).await?;
        sleep(CALLBACK_DELAY).await;
        // Callback: id, TX status (0 OK, 1 no ACK), transmit ticks (10 ms).
        let status = if self
            .inner
            .take_fault(|f| *f == Fault::FailNextSendDataCallback)
            .is_some()
        {
            0x01
        } else {
            0x00
        };
        self.request(0x13, &[cb, status, 0x00, 0x01]).await?;
        if status != 0 {
            return Ok(());
        }
        for reply in self.inner.run_responder(node, &data) {
            self.deliver(node, &reply, false).await?;
        }
        Ok(())
    }

    /// AddNodeToNetwork: mode 1 starts, mode 5 stops.
    async fn add_node(&mut self, p: &[u8]) -> io::Result<()> {
        let mode = p.first().copied().unwrap_or(0) & 0x0F;
        let cb = p.get(1).copied().unwrap_or(0);
        match mode {
            1 => {
                self.learn = Learn::Add { cb, joined: None };
                self.request(0x4A, &[cb, 1, 0, 0]).await?;
                self.learn_progress().await
            }
            5 => {
                let report = match std::mem::replace(&mut self.learn, Learn::Idle) {
                    Learn::Add {
                        joined: Some(id), ..
                    } => [cb, 6, id, 0],
                    Learn::Add { joined: None, .. } => [cb, 7, 0, 0],
                    _ => [cb, 6, 0, 0], // nothing was running: the stick says done
                };
                self.request(0x4A, &report).await
            }
            _ => Ok(()),
        }
    }

    /// RemoveNodeFromNetwork: mode 1 starts, mode 5 stops.
    async fn remove_node(&mut self, p: &[u8]) -> io::Result<()> {
        let mode = p.first().copied().unwrap_or(0) & 0x0F;
        let cb = p.get(1).copied().unwrap_or(0);
        match mode {
            1 => {
                self.learn = Learn::Remove { cb, removed: None };
                self.request(0x4B, &[cb, 1, 0, 0]).await?;
                self.learn_progress().await
            }
            5 => {
                let report = match std::mem::replace(&mut self.learn, Learn::Idle) {
                    Learn::Remove {
                        removed: Some(id), ..
                    } => [cb, 6, id, 0],
                    Learn::Remove { removed: None, .. } => [cb, 7, 0, 0],
                    _ => [cb, 6, 0, 0],
                };
                self.request(0x4B, &report).await
            }
            _ => Ok(()),
        }
    }

    /// If a pairing or removal is waiting and a node is armed, plays the status sequence.
    async fn learn_progress(&mut self) -> io::Result<()> {
        match self.learn {
            Learn::Add { cb, joined: None } => {
                let Some(node) = self.inner.state().arm_join.take() else {
                    return Ok(());
                };
                self.request(0x4A, &[cb, 2, 0, 0]).await?;
                // Adding a slave: node id, then its node information (length, basic, generic,
                // specific, command classes).
                let info_len = u8::try_from(3 + node.nif.len()).unwrap_or(u8::MAX);
                let mut adding = vec![cb, 3, node.id, info_len, 0x04, node.generic, node.specific];
                adding.extend_from_slice(&node.nif);
                self.request(0x4A, &adding).await?;
                self.request(0x4A, &[cb, 5, 0, 0]).await?;
                let id = node.id;
                {
                    let mut s = self.inner.state();
                    s.nodes.retain(|n| n.id != id);
                    s.nodes.push(node);
                }
                self.learn = Learn::Add {
                    cb,
                    joined: Some(id),
                };
            }
            Learn::Remove { cb, removed: None } => {
                let Some(id) = self.inner.state().arm_leave.take() else {
                    return Ok(());
                };
                self.request(0x4B, &[cb, 2, 0, 0]).await?;
                self.request(0x4B, &[cb, 3, id, 0]).await?;
                self.inner.state().nodes.retain(|n| n.id != id);
                self.learn = Learn::Remove {
                    cb,
                    removed: Some(id),
                };
            }
            _ => {}
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_get_version() {
        assert_eq!(encode(0, 0x15, &[]), vec![0x01, 0x03, 0x00, 0x15, 0xE9]);
    }

    #[test]
    fn decoder_skips_noise_and_flags_bad_checksums() {
        let mut d = Decoder::default();
        d.push(&[
            0x99, 0x01, 0x03, 0x00, 0x15, 0xE9, 0x01, 0x03, 0x00, 0x15, 0x00, 0x06,
        ]);
        assert_eq!(
            d.next_token(),
            Some(Token::Frame(HostFrame {
                kind: 0,
                func: 0x15,
                payload: vec![]
            }))
        );
        assert_eq!(d.next_token(), Some(Token::BadChecksum));
        assert_eq!(d.next_token(), Some(Token::Ack));
        assert_eq!(d.next_token(), None);
    }

    #[test]
    fn decoder_waits_for_the_rest_of_a_frame() {
        let mut d = Decoder::default();
        d.push(&[0x01, 0x03, 0x00]);
        assert_eq!(d.next_token(), None);
        d.push(&[0x15, 0xE9]);
        assert!(matches!(d.next_token(), Some(Token::Frame(_))));
    }
}
