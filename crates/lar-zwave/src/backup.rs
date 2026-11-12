//! NVM backup (D69, card BK): radio off, read in chunks, radio back on, also after an error.
//!
//! Protocol facts (Z-Wave JS, `packages/zwave-js/src/lib/controller/Controller.ts`:
//! `getBackupNVMRawTask`, `backupNVMRaw700`, `toggleRF`; `packages/serial/src/serialapi/nvm/
//! NVMOperationsMessages.ts` and `ExtendedNVMOperationsMessages.ts`):
//! - Order: radio off (0x10), open, reads, close, radio on (0x10). The radio goes on again in
//!   a `finally`, so also after an error.
//! - Function 0x2E has a 16-bit offset, function 0x3D (700/800 series) a 32-bit offset. Both use
//!   sub-commands 0 open, 1 read, 3 close (2, write, has no encoder here, D62).
//! - A read asks for up to 0xFF bytes (here: what fits one frame, see MAX_CHUNK_*). Status 0x00 is OK and 0xFF is "end of file"; both are
//!   good. An empty chunk makes Z-Wave JS retry with 48 bytes (`FALLBACK_NVM_CHUNK_SIZE`).
//! - The result is the raw bytes in order, `size` long (the size comes from Open). Z-Wave JS
//!   writes the same buffer as its raw backup, so nothing is added or changed here.
//! - Z-Wave JS picks 0x3D when the stick's capabilities list it. This function only has the
//!   link, so it tries 0x3D first and falls back to 0x2E when the stick does not answer or
//!   says "sub-command not supported" (status 4).

use tracing::{debug, warn};

use crate::Error;
use crate::api::{self, NvmOp, NvmReply};
use crate::serial::link::{Expect, Link};

/// The most data bytes a read reply can carry in one frame: the frame holds 252 payload bytes
/// ([`crate::serial::frame::MAX_PAYLOAD`]) and the reply starts with status, length and the
/// offset (4 bytes for 0x2E, 2 + 4 for 0x3D). Z-Wave JS asks for 255 and lets the stick cut the
/// answer; asking for what fits works the same on a real stick and cannot overflow a frame.
const MAX_CHUNK_LEGACY: u8 = 248;
/// Same for function 0x3D, whose reply has a 32-bit offset.
const MAX_CHUNK_EXT: u8 = 246;
/// The chunk size after a stick returns nothing for a long read (Z-Wave JS: 48).
const FALLBACK_CHUNK: u8 = 48;
/// Status: OK.
const STATUS_OK: u8 = 0x00;
/// Status: end of the NVM.
const STATUS_EOF: u8 = 0xFF;
/// Status of function 0x3D: the sub-command is not supported.
const STATUS_UNSUPPORTED: u8 = 0x04;
/// The largest NVM accepted. Real ones are well under 1 MiB; this stops a bad size field from
/// making the driver allocate gigabytes.
const MAX_NVM_SIZE: u32 = 8 * 1024 * 1024;

/// Which of the two NVM functions to use.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Flavor {
    /// Function 0x3D, 32-bit offsets.
    Ext,
    /// Function 0x2E, 16-bit offsets.
    Legacy,
}

impl Flavor {
    /// The largest read this function can answer in one frame.
    fn max_chunk(self) -> u8 {
        match self {
            Flavor::Ext => MAX_CHUNK_EXT,
            Flavor::Legacy => MAX_CHUNK_LEGACY,
        }
    }

    fn frame(self, op: NvmOp) -> crate::serial::frame::Frame {
        match self {
            Flavor::Ext => api::nvm_ext(op),
            Flavor::Legacy => api::nvm(op),
        }
    }

    fn parse(self, frame: &crate::serial::frame::Frame) -> Result<NvmReply, Error> {
        match self {
            Flavor::Ext => api::parse_nvm_ext(frame),
            Flavor::Legacy => api::parse_nvm(frame),
        }
    }

    /// Sends one NVM operation and parses the reply.
    async fn call(self, link: &Link, op: NvmOp) -> Result<NvmReply, Error> {
        let reply = link.request(self.frame(op), Expect::Response).await?;
        let frame = reply
            .response
            .ok_or_else(|| Error::Protocol("nvm: no response frame".into()))?;
        self.parse(&frame)
    }
}

/// Reads the whole NVM. `progress` gets (bytes read, total).
///
/// The radio is off while the NVM is read, so the protocol cannot write to it. It is turned on
/// again on every exit path.
pub(crate) async fn read_nvm(
    link: &Link,
    progress: &(dyn Fn(usize, usize) + Send + Sync),
) -> Result<Vec<u8>, Error> {
    // Even a failed or timed-out "off" may have reached the stick, so "on" is always sent.
    let off = set_radio(link, false).await;
    let result = match off {
        Ok(()) => dump(link, progress).await,
        Err(e) => Err(e),
    };
    let on = set_radio_on(link).await;
    match (result, on) {
        (Ok(data), Ok(())) => Ok(data),
        (Err(e), on) => {
            if let Err(on_err) = on {
                warn!("the radio could not be turned back on after a failed NVM backup: {on_err}");
            }
            Err(e)
        }
        (Ok(_), Err(e)) => Err(e),
    }
}

/// Turns the radio on, with one more try, because a radio left off means a deaf controller.
async fn set_radio_on(link: &Link) -> Result<(), Error> {
    match set_radio(link, true).await {
        Ok(()) => Ok(()),
        Err(Error::Closed) => Err(Error::Closed),
        Err(first) => {
            debug!("turning the radio on failed once: {first}");
            set_radio(link, true).await
        }
    }
}

/// Set RF Receive Mode, and check that the stick did it.
async fn set_radio(link: &Link, on: bool) -> Result<(), Error> {
    let reply = link
        .request(api::set_rf_receive_mode(on), Expect::Response)
        .await?;
    let frame = reply
        .response
        .ok_or_else(|| Error::Protocol("rf receive mode: no response frame".into()))?;
    if api::parse_rf_receive_mode(&frame)? {
        Ok(())
    } else {
        Err(Error::Rejected(if on {
            "turning the radio on"
        } else {
            "turning the radio off"
        }))
    }
}

/// Open, read everything, close. Close is sent whenever Open worked.
async fn dump(
    link: &Link,
    progress: &(dyn Fn(usize, usize) + Send + Sync),
) -> Result<Vec<u8>, Error> {
    let (flavor, size) = open(link).await?;
    let data = read_all(link, flavor, size, progress).await;
    let closed = flavor.call(link, NvmOp::Close).await.and_then(|r| {
        if r.status == STATUS_OK || r.status == STATUS_EOF {
            Ok(())
        } else {
            Err(Error::Rejected("closing the NVM"))
        }
    });
    match (data, closed) {
        (Ok(data), Ok(())) => Ok(data),
        // The data is complete and the radio will be on: a stick that is grumpy about Close
        // (Z-Wave JS notes 7.x sticks are) must not cost the backup. The reason is logged.
        (Ok(data), Err(e)) => {
            warn!("the NVM backup is complete, but closing the NVM failed: {e}");
            Ok(data)
        }
        (Err(e), closed) => {
            if let Err(close_err) = closed {
                debug!("closing the NVM after an error failed too: {close_err}");
            }
            Err(e)
        }
    }
}

/// Opens the NVM: 0x3D first, 0x2E if the stick does not know 0x3D. Returns the flavor and size.
async fn open(link: &Link) -> Result<(Flavor, usize), Error> {
    match Flavor::Ext.call(link, NvmOp::Open).await {
        Ok(r) if r.status == STATUS_OK || r.status == STATUS_EOF => {
            return Ok((Flavor::Ext, checked_size(r.size)?));
        }
        // A stick without 0x3D either stays silent or says "not supported".
        Ok(r) if r.status == STATUS_UNSUPPORTED => {
            debug!("extended NVM function refused (status 4); using the 16-bit one");
        }
        Err(Error::Timeout(_)) => {
            debug!("no answer to the extended NVM function; using the 16-bit one");
        }
        Ok(_) => return Err(Error::Rejected("opening the NVM")),
        Err(e) => return Err(e),
    }
    let r = Flavor::Legacy.call(link, NvmOp::Open).await?;
    if r.status != STATUS_OK && r.status != STATUS_EOF {
        return Err(Error::Rejected("opening the NVM"));
    }
    Ok((Flavor::Legacy, checked_size(r.size)?))
}

/// Rejects a size of 0 or one that is absurdly large.
fn checked_size(size: u32) -> Result<usize, Error> {
    if size == 0 || size > MAX_NVM_SIZE {
        return Err(Error::Protocol(format!(
            "the stick reports an NVM size of {size}"
        )));
    }
    Ok(size as usize)
}

/// Reads `size` bytes in the largest chunks the stick gives.
async fn read_all(
    link: &Link,
    flavor: Flavor,
    size: usize,
    progress: &(dyn Fn(usize, usize) + Send + Sync),
) -> Result<Vec<u8>, Error> {
    // 0x2E carries a 16-bit offset; a bigger NVM would silently read the wrong bytes.
    if flavor == Flavor::Legacy && size > 0x1_0000 {
        return Err(Error::Protocol(format!(
            "an NVM of {size} bytes needs the extended NVM function, which the stick lacks"
        )));
    }
    let mut data = Vec::with_capacity(size);
    let mut chunk = flavor.max_chunk();
    while data.len() < size {
        let offset = data.len();
        let want = usize::from(chunk).min(size - offset);
        // `want` is at most 0xFF, so the cast cannot lose bits; the offset is below `size`.
        let r = flavor
            .call(
                link,
                NvmOp::Read {
                    offset: offset as u32,
                    len: want as u8,
                },
            )
            .await?;
        if r.status != STATUS_OK && r.status != STATUS_EOF {
            return Err(Error::Rejected("an NVM read"));
        }
        if r.data.is_empty() {
            if chunk > FALLBACK_CHUNK {
                // Some SDK versions answer a read that is too long with nothing.
                chunk = FALLBACK_CHUNK;
                continue;
            }
            return Err(Error::Protocol(format!(
                "the stick returned no NVM data at offset {offset}"
            )));
        }
        let take = r.data.len().min(size - offset);
        data.extend_from_slice(&r.data[..take]);
        if usize::from(chunk) > take {
            chunk = take as u8; // take < chunk <= 0xFF
        }
        progress(data.len(), size);
        if r.status == STATUS_EOF && data.len() < size {
            // Z-Wave JS pads with zeros here; a short image is better reported than hidden.
            return Err(Error::Protocol(format!(
                "the NVM ended at {} of {size} bytes",
                data.len()
            )));
        }
    }
    Ok(data)
}

#[cfg(test)]
mod tests {
    // The tests are here, not in `tests/`, because `read_nvm` is `pub(crate)`.
    use std::sync::Mutex;

    use mock_zwave::{MockConfig, MockStick};
    use tokio::io::{AsyncReadExt, AsyncWriteExt, DuplexStream};

    use super::*;
    use crate::serial::frame::{Decoder, Frame, FrameType, Token};
    use crate::serial::link::Timings;

    fn config(nvm: Vec<u8>, ext: bool) -> MockConfig {
        MockConfig {
            home_id: 0xCAFE_F00D,
            own_node: 1,
            library: "Z-Wave 7.21".to_string(),
            chip: (7, 0),
            nodes: vec![],
            nvm,
            supports_node_id_setup: true,
            supports_nvm_ext: ext,
        }
    }

    fn patterned(n: usize) -> Vec<u8> {
        (0..n).map(|i| (i * 7 + i / 251) as u8).collect()
    }

    fn rig(nvm: Vec<u8>, ext: bool) -> (MockStick, Link) {
        let (stick, io) = MockStick::spawn(config(nvm, ext));
        let (link, _rx) = Link::spawn(io, Timings::default());
        (stick, link)
    }

    type Seen = std::sync::Arc<Mutex<Vec<(usize, usize)>>>;

    fn recorder() -> (Seen, impl Fn(usize, usize) + Send + Sync) {
        let seen = Seen::default();
        let s2 = seen.clone();
        (seen, move |a, b| s2.lock().unwrap().push((a, b)))
    }

    #[tokio::test(start_paused = true)]
    async fn ext_reads_64_kib_exactly() {
        let nvm = patterned(65536);
        let (stick, link) = rig(nvm.clone(), true);
        let (seen, progress) = recorder();
        let got = read_nvm(&link, &progress).await.unwrap();
        assert_eq!(got, nvm);
        assert!(stick.rf_on());
        let f = stick.functions();
        assert_eq!(f.first(), Some(&0x10));
        assert_eq!(f[1], 0x3D);
        assert!(f[1..f.len() - 1].iter().all(|x| *x == 0x3D));
        assert_eq!(&f[f.len() - 1..], &[0x10]);
        // off, open, 267 reads (65536 / 246 rounded up), close, on
        assert_eq!(f.len(), 1 + 1 + 267 + 1 + 1);
        link.close().await;
        let seen = seen.lock().unwrap();
        assert_eq!(seen.last(), Some(&(65536, 65536)));
        assert!(seen.windows(2).all(|w| w[0].0 < w[1].0));
    }

    #[tokio::test(start_paused = true)]
    async fn legacy_fallback_when_stick_lacks_ext() {
        // A 16-bit size field cannot say 65536, so this image is a little under 64 KiB.
        let nvm = patterned(60000);
        let (stick, link) = rig(nvm.clone(), false);
        let got = read_nvm(&link, &|_, _| {}).await.unwrap();
        assert_eq!(got, nvm);
        assert!(stick.rf_on());
        let f = stick.functions();
        // off, 0x3D open (no answer), 0x2E open, reads, close, on
        assert_eq!(&f[..3], &[0x10, 0x3D, 0x2E]);
        assert_eq!(f[f.len() - 2], 0x2E);
        assert_eq!(f[f.len() - 1], 0x10);
        assert!(f[2..f.len() - 1].iter().all(|x| *x == 0x2E));
        link.close().await;
    }

    #[tokio::test(start_paused = true)]
    async fn small_and_odd_sizes() {
        for n in [1usize, 245, 246, 247, 248, 249, 492, 1000] {
            let nvm = patterned(n);
            let (stick, link) = rig(nvm.clone(), true);
            assert_eq!(read_nvm(&link, &|_, _| {}).await.unwrap(), nvm, "size {n}");
            assert!(stick.rf_on());
            link.close().await;
        }
    }

    #[tokio::test(start_paused = true)]
    async fn silent_stick_gives_a_timeout_error() {
        // Nothing reads the other end: the radio request itself times out, and the error is
        // returned without a panic.
        let (a, _b) = tokio::io::duplex(4096);
        let (link, _rx) = Link::spawn(a, Timings::default());
        let err = read_nvm(&link, &|_, _| {}).await.unwrap_err();
        assert!(matches!(err, Error::Timeout(_)), "{err:?}");
        link.close().await;
    }

    /// A scripted stick over a duplex: answers each host frame from `script`, which gets the
    /// function and payload and returns the response payload (None: no answer).
    struct Script {
        io: DuplexStream,
        dec: Decoder,
    }

    impl Script {
        async fn next(&mut self) -> Frame {
            loop {
                while let Some(t) = self.dec.next_token() {
                    if let Token::Frame(f) = t {
                        return f;
                    }
                }
                let mut b = [0u8; 512];
                let n = self.io.read(&mut b).await.unwrap();
                assert!(n > 0, "link closed");
                self.dec.push(&b[..n]);
            }
        }
        async fn reply(&mut self, func: u8, payload: &[u8]) {
            self.io.write_all(&[0x06]).await.unwrap();
            let f = Frame {
                kind: FrameType::Response,
                func,
                payload: payload.to_vec(),
            };
            self.io.write_all(&f.encode()).await.unwrap();
        }
    }

    #[tokio::test(start_paused = true)]
    async fn rejected_read_halfway_closes_and_turns_radio_on() {
        let (a, b) = tokio::io::duplex(4096);
        let (link, _rx) = Link::spawn(a, Timings::default());
        let mut s = Script {
            io: b,
            dec: Decoder::default(),
        };
        let host = tokio::spawn({
            let link = link.clone();
            async move { read_nvm(&link, &|_, _| {}).await }
        });
        let mut seen = Vec::new();
        let mut reads = 0;
        loop {
            let f = s.next().await;
            seen.push((f.func, f.payload.first().copied()));
            match (f.func, f.payload.first().copied()) {
                (0x10, _) => s.reply(0x10, &[1]).await,
                (0x3D, Some(0)) => s.reply(0x3D, &[0, 1, 0, 0, 2, 0, 0b1011]).await,
                (0x3D, Some(1)) => {
                    reads += 1;
                    if reads == 1 {
                        let mut p = vec![0, 246, 0, 0, 0, 0];
                        p.extend(std::iter::repeat_n(7u8, 246));
                        s.reply(0x3D, &p).await;
                    } else {
                        // status 1: error
                        s.reply(0x3D, &[1, 0, 0, 0, 0, 0]).await;
                    }
                }
                (0x3D, Some(3)) => s.reply(0x3D, &[0, 0, 0, 0, 0, 0]).await,
                other => panic!("unexpected {other:?}"),
            }
            if f.func == 0x10 && f.payload == [1] {
                break;
            }
        }
        let err = host.await.unwrap().unwrap_err();
        assert_eq!(err, Error::Rejected("an NVM read"));
        let funcs: Vec<_> = seen.iter().map(|x| x.0).collect();
        assert_eq!(funcs, vec![0x10, 0x3D, 0x3D, 0x3D, 0x3D, 0x10]);
        assert_eq!(seen[4], (0x3D, Some(3)), "close was sent");
        link.close().await;
    }

    #[tokio::test(start_paused = true)]
    async fn empty_chunk_falls_back_to_48_bytes() {
        let (a, b) = tokio::io::duplex(4096);
        let (link, _rx) = Link::spawn(a, Timings::default());
        let mut s = Script {
            io: b,
            dec: Decoder::default(),
        };
        let host = tokio::spawn({
            let link = link.clone();
            async move { read_nvm(&link, &|_, _| {}).await }
        });
        let mut lens = Vec::new();
        loop {
            let f = s.next().await;
            match (f.func, f.payload.first().copied()) {
                (0x10, _) => s.reply(0x10, &[1]).await,
                (0x3D, Some(0)) => s.reply(0x3D, &[0, 1, 0, 0, 0, 100, 0b1011]).await,
                (0x3D, Some(1)) => {
                    let len = f.payload[1];
                    let off = u32::from_be_bytes([
                        f.payload[2],
                        f.payload[3],
                        f.payload[4],
                        f.payload[5],
                    ]);
                    lens.push(len);
                    if len > 48 {
                        s.reply(0x3D, &[0, 0, 0, 0, 0, 0]).await; // nothing
                    } else {
                        let eof = off + u32::from(len) >= 100;
                        let mut p = vec![if eof { 0xFF } else { 0 }, len];
                        p.extend_from_slice(&off.to_be_bytes());
                        p.extend((0..len).map(|i| (off as u8).wrapping_add(i)));
                        s.reply(0x3D, &p).await;
                    }
                }
                (0x3D, Some(3)) => s.reply(0x3D, &[0, 0, 0, 0, 0, 0]).await,
                other => panic!("unexpected {other:?}"),
            }
            if f.func == 0x10 && f.payload == [1] {
                break;
            }
        }
        let got = host.await.unwrap().unwrap();
        assert_eq!(lens, vec![100, 48, 48, 4]);
        assert_eq!(got, (0..100u8).collect::<Vec<_>>());
        link.close().await;
    }

    #[tokio::test(start_paused = true)]
    async fn bad_size_is_an_error_and_radio_is_restored() {
        let (stick, link) = rig(vec![], true); // size 0
        let err = read_nvm(&link, &|_, _| {}).await.unwrap_err();
        assert!(matches!(err, Error::Protocol(_)), "{err:?}");
        assert!(stick.rf_on());
        link.close().await;
    }
}
