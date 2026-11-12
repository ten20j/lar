//! Tests for the link layer (card LK). A scripted peer plays the stick over `tokio::io::duplex`
//! with paused time; the last test uses `MockStick` in real time.

use std::time::Duration;

use lar_zwave::Error;
use lar_zwave::api;
use lar_zwave::serial::frame::{Decoder, Frame, FrameType, Token};
use lar_zwave::serial::link::{Expect, Link, Timings};
use tokio::io::{AsyncReadExt, AsyncWriteExt, DuplexStream};
use tokio::time::Instant;

const ACK: u8 = 0x06;
const NAK: u8 = 0x15;
const CAN: u8 = 0x18;

struct Peer {
    io: DuplexStream,
    dec: Decoder,
}

impl Peer {
    /// Reads the next raw token (ACK, NAK, CAN or frame).
    async fn token(&mut self) -> Token {
        loop {
            if let Some(t) = self.dec.next_token() {
                return t;
            }
            let mut b = [0u8; 256];
            let n = self.io.read(&mut b).await.unwrap();
            assert!(n > 0, "the link closed the stream");
            self.dec.push(&b[..n]);
        }
    }

    /// Reads the next frame, skipping the link's ACKs.
    async fn frame(&mut self) -> Frame {
        loop {
            match self.token().await {
                Token::Ack => {}
                Token::Frame(f) => return f,
                other => panic!("expected a frame, got {other:?}"),
            }
        }
    }

    async fn send(&mut self, bytes: &[u8]) {
        self.io.write_all(bytes).await.unwrap();
    }

    async fn send_frame(&mut self, f: &Frame) {
        self.send(&f.encode()).await;
    }

    /// Reads the link's opening NAK.
    async fn open(&mut self) {
        assert_eq!(self.token().await, Token::Nak);
    }
}

fn setup(timings: Timings) -> (Link, tokio::sync::mpsc::Receiver<Frame>, Peer) {
    let (a, b) = tokio::io::duplex(4096);
    let (link, rx) = Link::spawn(a, timings);
    (
        link,
        rx,
        Peer {
            io: b,
            dec: Decoder::default(),
        },
    )
}

fn response(func: u8, payload: &[u8]) -> Frame {
    Frame {
        kind: FrameType::Response,
        func,
        payload: payload.to_vec(),
    }
}

fn callback(func: u8, payload: &[u8]) -> Frame {
    Frame::request(func, payload.to_vec())
}

fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}

#[tokio::test(start_paused = true)]
async fn request_ack_response() {
    let (link, _rx, mut peer) = setup(Timings::default());
    peer.open().await;
    let req = tokio::spawn({
        let link = link.clone();
        async move { link.request(api::get_version(), Expect::Response).await }
    });
    assert_eq!(peer.frame().await, api::get_version());
    peer.send(&[ACK]).await;
    let r = response(0x15, b"Z-Wave 7.21\0\x07");
    peer.send_frame(&r).await;
    assert_eq!(peer.token().await, Token::Ack); // the link ACKs the response
    let reply = req.await.unwrap().unwrap();
    assert_eq!(reply.response, Some(r));
    assert_eq!(reply.callback, None);
}

#[tokio::test(start_paused = true)]
async fn no_ack_resends_with_growing_waits_then_times_out() {
    let (link, _rx, mut peer) = setup(Timings::default());
    peer.open().await;
    let start = Instant::now();
    let req = tokio::spawn({
        let link = link.clone();
        async move { link.request(api::get_version(), Expect::Response).await }
    });
    let mut at = Vec::new();
    for _ in 0..4 {
        assert_eq!(peer.frame().await, api::get_version());
        at.push(start.elapsed());
    }
    assert_eq!(
        at,
        vec![ms(0), ms(1700), ms(1700 + 2700), ms(1700 + 2700 + 3700)]
    );
    assert_eq!(req.await.unwrap(), Err(Error::Timeout("ack")));
    assert_eq!(start.elapsed(), ms(1700 + 2700 + 3700 + 1600));
}

#[tokio::test(start_paused = true)]
async fn nak_and_can_send_the_frame_again() {
    let (link, _rx, mut peer) = setup(Timings::default());
    peer.open().await;
    let start = Instant::now();
    let req = tokio::spawn({
        let link = link.clone();
        async move { link.request(api::get_version(), Expect::AckOnly).await }
    });
    assert_eq!(peer.frame().await, api::get_version());
    peer.send(&[NAK]).await;
    assert_eq!(peer.frame().await, api::get_version());
    assert_eq!(start.elapsed(), ms(100)); // first wait: 100 ms
    peer.send(&[CAN]).await;
    assert_eq!(peer.frame().await, api::get_version());
    assert_eq!(start.elapsed(), ms(100 + 1100));
    peer.send(&[ACK]).await;
    assert!(req.await.unwrap().is_ok());
}

#[tokio::test(start_paused = true)]
async fn a_bad_checksum_is_nakked_and_the_resend_completes() {
    let (link, _rx, mut peer) = setup(Timings::default());
    peer.open().await;
    let req = tokio::spawn({
        let link = link.clone();
        async move { link.request(api::get_version(), Expect::Response).await }
    });
    peer.frame().await;
    peer.send(&[ACK]).await;
    let r = response(0x15, b"Z-Wave 7.21\0\x07");
    let mut bad = r.encode();
    *bad.last_mut().unwrap() ^= 0x55;
    peer.send(&bad).await;
    assert_eq!(peer.token().await, Token::Nak);
    peer.send_frame(&r).await;
    assert_eq!(req.await.unwrap().unwrap().response, Some(r));
}

fn send_data_req() -> Frame {
    api::send_data(5, &[0x20, 0x02], 0x25, 0x42)
}

#[tokio::test(start_paused = true)]
async fn send_data_waits_for_its_own_callback() {
    let (link, _rx, mut peer) = setup(Timings::default());
    peer.open().await;
    let req = tokio::spawn({
        let link = link.clone();
        async move {
            link.request(
                send_data_req(),
                Expect::ResponseThenCallback { callback_id: 0x42 },
            )
            .await
        }
    });
    peer.frame().await;
    peer.send(&[ACK]).await;
    peer.send_frame(&response(0x13, &[1])).await;
    peer.send_frame(&callback(0x13, &[0x41, 0x00])).await; // another id: dropped
    let good = callback(0x13, &[0x42, 0x00]);
    peer.send_frame(&good).await;
    let reply = req.await.unwrap().unwrap();
    assert_eq!(reply.response, Some(response(0x13, &[1])));
    assert_eq!(reply.callback, Some(good));
}

#[tokio::test(start_paused = true)]
async fn send_data_callback_times_out_after_65_seconds() {
    let (link, _rx, mut peer) = setup(Timings::default());
    peer.open().await;
    let start = Instant::now();
    let req = tokio::spawn({
        let link = link.clone();
        async move {
            link.request(
                send_data_req(),
                Expect::ResponseThenCallback { callback_id: 0x42 },
            )
            .await
        }
    });
    peer.frame().await;
    peer.send(&[ACK]).await;
    peer.send_frame(&response(0x13, &[1])).await;
    assert_eq!(req.await.unwrap(), Err(Error::Timeout("callback")));
    assert_eq!(start.elapsed(), Duration::from_secs(65));
}

#[tokio::test(start_paused = true)]
async fn response_timeout_is_ten_seconds() {
    let (link, _rx, mut peer) = setup(Timings::default());
    peer.open().await;
    let start = Instant::now();
    let req = tokio::spawn({
        let link = link.clone();
        async move { link.request(api::get_version(), Expect::Response).await }
    });
    peer.frame().await;
    peer.send(&[ACK]).await;
    assert_eq!(req.await.unwrap(), Err(Error::Timeout("response")));
    assert_eq!(start.elapsed(), Duration::from_secs(10));
}

#[tokio::test(start_paused = true)]
async fn not_accepted_returns_at_once_without_a_callback() {
    let (link, _rx, mut peer) = setup(Timings::default());
    peer.open().await;
    let start = Instant::now();
    let req = tokio::spawn({
        let link = link.clone();
        async move {
            link.request(
                send_data_req(),
                Expect::ResponseThenCallback { callback_id: 0x42 },
            )
            .await
        }
    });
    peer.frame().await;
    peer.send(&[ACK]).await;
    peer.send_frame(&response(0x13, &[0])).await;
    let reply = req.await.unwrap().unwrap();
    assert_eq!(reply.response, Some(response(0x13, &[0])));
    assert_eq!(reply.callback, None);
    assert_eq!(start.elapsed(), Duration::ZERO);
}

#[tokio::test(start_paused = true)]
async fn an_unsolicited_frame_goes_to_the_receiver_and_the_request_completes() {
    let (link, mut rx, mut peer) = setup(Timings::default());
    peer.open().await;
    let req = tokio::spawn({
        let link = link.clone();
        async move { link.request(api::get_version(), Expect::Response).await }
    });
    peer.frame().await;
    peer.send(&[ACK]).await;
    let app = callback(0x04, &[0x00, 0x05, 0x03, 0x20, 0x01, 0xFF]);
    peer.send_frame(&app).await;
    peer.send_frame(&response(0x15, b"Z-Wave 7.21\0\x07")).await;
    assert!(req.await.unwrap().is_ok());
    assert_eq!(rx.recv().await, Some(app));
}

#[tokio::test(start_paused = true)]
async fn an_unsolicited_frame_with_no_request_is_delivered_and_acked() {
    let (_link, mut rx, mut peer) = setup(Timings::default());
    peer.open().await;
    let app = callback(0x49, &[0x84, 0x05]);
    peer.send_frame(&app).await;
    assert_eq!(rx.recv().await, Some(app));
    assert_eq!(peer.token().await, Token::Ack);
}

#[tokio::test(start_paused = true)]
async fn requests_run_one_after_the_other_in_order() {
    let (link, _rx, mut peer) = setup(Timings::default());
    peer.open().await;
    let a = api::get_version();
    let b = api::memory_get_id();
    let (la, lb) = (link.clone(), link.clone());
    let (a2, b2) = (a.clone(), b.clone());
    let both = tokio::spawn(async move {
        tokio::join!(
            la.request(a2, Expect::Response),
            lb.request(b2, Expect::Response)
        )
    });
    assert_eq!(peer.frame().await, a);
    // The second frame must not be written before the first one is done.
    let early = tokio::time::timeout(ms(500), peer.token()).await;
    assert!(early.is_err(), "second request was sent too early");
    peer.send(&[ACK]).await;
    peer.send_frame(&response(0x15, b"Z\0\x07")).await;
    assert_eq!(peer.frame().await, b);
    peer.send(&[ACK]).await;
    peer.send_frame(&response(0x20, &[0, 0, 0, 1, 1])).await;
    let (ra, rb) = both.await.unwrap();
    assert_eq!(ra.unwrap().response.unwrap().func, 0x15);
    assert_eq!(rb.unwrap().response.unwrap().func, 0x20);
}

#[tokio::test(start_paused = true)]
async fn garbage_then_a_good_frame() {
    let (link, _rx, mut peer) = setup(Timings::default());
    peer.open().await;
    let req = tokio::spawn({
        let link = link.clone();
        async move { link.request(api::get_version(), Expect::Response).await }
    });
    peer.frame().await;
    peer.send(&[ACK, 0xDE, 0xAD, 0xBE, 0xEF]).await;
    let r = response(0x15, b"Z-Wave 7.21\0\x07");
    peer.send_frame(&r).await;
    assert_eq!(req.await.unwrap().unwrap().response, Some(r));
}

#[tokio::test(start_paused = true)]
async fn half_a_frame_is_dropped_after_1500_ms() {
    let (_link, mut rx, mut peer) = setup(Timings::default());
    peer.open().await;
    let whole = callback(0x49, &[0x84, 0x05]).encode();
    peer.send(&whole[..3]).await;
    tokio::time::sleep(ms(1600)).await;
    // The rest of the old frame would now be noise; a fresh good frame must come through alone.
    let good = callback(0x49, &[0x84, 0x06]);
    peer.send_frame(&good).await;
    assert_eq!(rx.recv().await, Some(good));
    assert!(rx.try_recv().is_err());
}

#[tokio::test(start_paused = true)]
async fn a_function_outside_the_allow_list_writes_nothing() {
    let (link, _rx, mut peer) = setup(Timings::default());
    peer.open().await;
    // 0x42 is SetDefault: there is no encoder for it, and the link refuses it too.
    let r = link
        .request(Frame::request(0x42, vec![]), Expect::AckOnly)
        .await;
    assert!(matches!(r, Err(Error::Rejected(_))));
    assert!(
        tokio::time::timeout(ms(500), peer.token()).await.is_err(),
        "bytes were written"
    );
}

#[tokio::test(start_paused = true)]
async fn close_gives_pending_requests_closed_and_ends_the_receiver() {
    let (link, mut rx, mut peer) = setup(Timings::default());
    peer.open().await;
    let req = tokio::spawn({
        let link = link.clone();
        async move { link.request(api::get_version(), Expect::Response).await }
    });
    peer.frame().await;
    link.close().await;
    assert_eq!(req.await.unwrap(), Err(Error::Closed));
    assert_eq!(rx.recv().await, None);
    assert_eq!(
        link.request(api::get_version(), Expect::Response).await,
        Err(Error::Closed)
    );
}

#[tokio::test(start_paused = true)]
async fn end_of_stream_gives_closed() {
    let (link, mut rx, mut peer) = setup(Timings::default());
    peer.open().await;
    let req = tokio::spawn({
        let link = link.clone();
        async move { link.request(api::get_version(), Expect::Response).await }
    });
    peer.frame().await;
    drop(peer);
    assert_eq!(req.await.unwrap(), Err(Error::Closed));
    assert_eq!(rx.recv().await, None);
}

#[tokio::test(start_paused = true)]
async fn the_first_byte_written_is_a_nak() {
    let (a, mut b) = tokio::io::duplex(64);
    let (_link, _rx) = Link::spawn(a, Timings::default());
    let mut first = [0u8; 1];
    b.read_exact(&mut first).await.unwrap();
    assert_eq!(first[0], NAK);
}

#[tokio::test]
async fn get_version_round_trip_against_mock_stick() {
    use mock_zwave::{MockConfig, MockStick};
    let cfg = MockConfig {
        home_id: 0xCAFE_F00D,
        own_node: 1,
        library: "Z-Wave 7.21".to_string(),
        chip: (7, 0),
        nodes: vec![],
        nvm: vec![0; 16],
        supports_node_id_setup: true,
        supports_nvm_ext: true,
    };
    let (_stick, io) = MockStick::spawn(cfg);
    let (link, _rx) = Link::spawn(io, Timings::default());
    let reply = link
        .request(api::get_version(), Expect::Response)
        .await
        .unwrap();
    let v = api::parse_version(&reply.response.unwrap()).unwrap();
    assert_eq!(v.library, "Z-Wave 7.21");
    link.close().await;
}
