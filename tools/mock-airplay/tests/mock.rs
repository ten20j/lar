//! Tests for the mock HomePod. The sender is the test itself: `TransientClient`, `FramedSession` and
//! the plist, RTSP and RTP codecs, with nothing from `lar-airplay`'s conn, stream or session code.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};

use lar_airplay::consts::{
    BPLIST_TYPE, CONTROL_READ, CONTROL_SALT, CONTROL_WRITE, EVENTS_READ, EVENTS_SALT, EVENTS_WRITE,
};
use lar_airplay::plist::{Value, from_bplist, to_bplist};
use lar_airplay::rtp::{
    AudioHeader, NtpTime, RetransmitRequest, SyncPacket, TimingPacket, retransmit_reply,
    timing_reply,
};
use lar_airplay::rtsp::{Request, Response, parse_request, parse_response};
use lar_hap::cipher::{self, FramedSession};
use lar_hap::kdf::derive_pair;
use lar_hap::pairing::{PairingError, TransientClient};
use lar_hap::tlv8::ErrorCode;
use lar_hap::{FixedRandom, Key32, SessionKey};
use mock_airplay::{Fault, MockConfig, MockEvent, MockReceiver};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpStream, UdpSocket};

const WAIT: Duration = Duration::from_secs(2);

async fn start(faults: Vec<Fault>) -> MockReceiver {
    MockReceiver::start(MockConfig {
        name: "Kitchen".into(),
        model: "AudioAccessory5,1".into(),
        initial_volume_db: -20.0,
        faults,
    })
    .await
    .unwrap()
}

/// A sender's TCP side: plain until `try_pair` succeeds, then encrypted.
struct Client {
    stream: TcpStream,
    framed: Option<FramedSession>,
    plain: Vec<u8>,
    cseq: u32,
}

impl Client {
    async fn connect(addr: SocketAddr) -> Self {
        Self {
            stream: TcpStream::connect(addr).await.unwrap(),
            framed: None,
            plain: Vec::new(),
            cseq: 0,
        }
    }

    async fn send(&mut self, req: &Request) {
        let bytes = req.encode();
        let wire = match self.framed.as_mut() {
            Some(f) => f.seal(&bytes),
            None => bytes,
        };
        self.stream.write_all(&wire).await.unwrap();
    }

    async fn recv(&mut self) -> Response {
        tokio::time::timeout(WAIT, async {
            let mut buf = vec![0u8; 4096];
            loop {
                if let Some((resp, used)) = parse_response(&self.plain).unwrap() {
                    self.plain.drain(..used);
                    return resp;
                }
                let n = self.stream.read(&mut buf).await.unwrap();
                assert!(n > 0, "the mock closed the connection");
                match self.framed.as_mut() {
                    Some(f) => {
                        f.push(&buf[..n]);
                        self.plain.extend(f.open_available().unwrap());
                    }
                    None => self.plain.extend_from_slice(&buf[..n]),
                }
            }
        })
        .await
        .expect("no answer from the mock")
    }

    async fn call(&mut self, req: Request) -> Response {
        let req = req.with_header("CSeq", self.cseq);
        self.cseq += 1;
        self.send(&req).await;
        self.recv().await
    }

    /// pyatv `hap_transient.py`: /pair-pin-start, then M1 to M4. Encrypts the connection on success.
    async fn try_pair(&mut self) -> Result<SessionKey, PairingError> {
        let post = |path: &str, body: Vec<u8>| {
            let req = Request::new("POST", path, "HTTP/1.1");
            if body.is_empty() {
                req
            } else {
                req.with_body("application/octet-stream", body)
            }
        };
        self.call(post("/pair-pin-start", vec![])).await;
        let mut client = TransientClient::new();
        let m1 = client.m1();
        let m2 = self.call(post("/pair-setup", m1)).await.body;
        let rng = Arc::new(FixedRandom::new(7));
        let (mut client, m3) = tokio::task::spawn_blocking(move || {
            let m3 = client.m3(&m2, &*rng);
            (client, m3)
        })
        .await
        .unwrap();
        let m3 = m3?;
        let m4 = self.call(post("/pair-setup", m3)).await.body;
        let key = client.finish(&m4)?;
        let keys = derive_pair(&key, CONTROL_SALT, CONTROL_WRITE, CONTROL_READ);
        self.framed = Some(FramedSession::new(keys));
        Ok(key)
    }
}

fn setup1(timing_port: u16) -> Request {
    let body = Value::dict(vec![
        ("deviceID", Value::String("02:11:22:33:44:55".into())),
        ("sessionUUID", Value::String("0123".into())),
        ("timingPort", Value::Int(i64::from(timing_port))),
        ("timingProtocol", Value::String("NTP".into())),
        ("name", Value::String("Lar".into())),
    ]);
    Request::new("SETUP", "rtsp://127.0.0.1/1234", "RTSP/1.0")
        .with_body(BPLIST_TYPE, to_bplist(&body))
}

fn setup2(control_port: u16, shk: &[u8]) -> Request {
    let stream = Value::dict(vec![
        ("audioFormat", Value::Int(0x800)),
        ("audioMode", Value::String("default".into())),
        ("controlPort", Value::Int(i64::from(control_port))),
        ("ct", Value::Int(1)),
        ("isMedia", Value::Bool(true)),
        ("shk", Value::Data(shk.to_vec())),
        ("spf", Value::Int(352)),
        ("sr", Value::Int(44_100)),
        ("type", Value::Int(96)),
    ]);
    let body = Value::dict(vec![("streams", Value::Array(vec![stream]))]);
    Request::new("SETUP", "rtsp://127.0.0.1/1234", "RTSP/1.0")
        .with_body(BPLIST_TYPE, to_bplist(&body))
}

fn port_of(dict: &Value, key: &str) -> u16 {
    u16::try_from(dict.get(key).and_then(Value::as_int).unwrap()).unwrap()
}

/// pyatv `airplayv2.py`: header ‖ sealed payload ‖ the 8 counter bytes; AAD is header bytes 4 to 11.
fn audio_packet(shk: &Key32, counter: u64, seq: u16, payload: &[u8]) -> Vec<u8> {
    let header = AudioHeader {
        first: seq == 1,
        seq,
        timestamp: u32::from(seq) * 352,
        ssrc: 1234,
    }
    .encode();
    let mut out = header.to_vec();
    out.extend(cipher::seal(
        shk,
        cipher::nonce(counter),
        &header[4..12],
        payload,
    ));
    out.extend(counter.to_le_bytes());
    out
}

/// A sender with both SETUPs done and its own UDP sockets.
struct Stream {
    client: Client,
    timing: UdpSocket,
    control: UdpSocket,
    audio: UdpSocket,
    data_addr: SocketAddr,
    mock_control: SocketAddr,
    event_port: u16,
    key: Option<SessionKey>,
    shk: Key32,
}

async fn stream(mock: &MockReceiver, pair: bool) -> Stream {
    let mut client = Client::connect(mock.addr()).await;
    let key = if pair {
        Some(client.try_pair().await.unwrap())
    } else {
        None
    };
    let timing = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let control = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let audio = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let resp = client
        .call(setup1(timing.local_addr().unwrap().port()))
        .await;
    assert_eq!(resp.status, 200);
    let event_port = port_of(&from_bplist(&resp.body).unwrap(), "eventPort");
    // Like a real HomePod, the mock answers the stream SETUP only after a timing answer.
    answer_timing(&timing).await;
    let shk = Key32::from_bytes([9u8; 32]);
    let resp = client
        .call(setup2(control.local_addr().unwrap().port(), shk.as_bytes()))
        .await;
    assert_eq!(resp.status, 200);
    let reply = from_bplist(&resp.body).unwrap();
    let first = &reply.get("streams").unwrap().as_array().unwrap()[0];
    let data_addr = SocketAddr::from(([127, 0, 0, 1], port_of(first, "dataPort")));
    let mock_control = SocketAddr::from(([127, 0, 0, 1], port_of(first, "controlPort")));
    Stream {
        client,
        timing,
        control,
        audio,
        data_addr,
        mock_control,
        event_port,
        key,
        shk,
    }
}

/// Answers the next timing request on the sender's timing socket, as the sender's TimingServer does.
async fn answer_timing(timing: &UdpSocket) {
    let (bytes, from) = recv_udp(timing).await;
    let request = TimingPacket::decode(&bytes).unwrap();
    assert!(!request.reply);
    let reply = timing_reply(&request, NtpTime(5 << 32));
    timing.send_to(&reply.encode(), from).await.unwrap();
}

async fn recv_udp(sock: &UdpSocket) -> (Vec<u8>, SocketAddr) {
    let mut buf = vec![0u8; 4096];
    let (n, from) = tokio::time::timeout(WAIT, sock.recv_from(&mut buf))
        .await
        .expect("no datagram")
        .unwrap();
    buf.truncate(n);
    (buf, from)
}

#[tokio::test]
async fn plain_info_gives_the_configured_name_and_model() {
    let mock = start(vec![]).await;
    let mut client = Client::connect(mock.addr()).await;
    let resp = client.call(Request::new("GET", "/info", "RTSP/1.0")).await;
    assert_eq!(resp.status, 200);
    assert_eq!(resp.header("CSeq"), Some("0"));
    let info = from_bplist(&resp.body).unwrap();
    assert_eq!(info.get("name").and_then(Value::as_str), Some("Kitchen"));
    assert_eq!(
        info.get("model").and_then(Value::as_str),
        Some("AudioAccessory5,1")
    );
    assert_eq!(
        info.get("initialVolume").and_then(Value::as_real),
        Some(-20.0)
    );
    // Bits 38 and 43 (AirPlay 2, transient pairing) are set, as on a real HomePod.
    let features = info.get("features").and_then(Value::as_int).unwrap();
    assert!(features & (1 << 38) != 0 && features & (1 << 43) != 0);
    assert!(info.get("statusFlags").and_then(Value::as_int).is_some());
    let events = mock.events();
    assert_eq!(events[0], MockEvent::Connected);
    assert!(events.contains(&MockEvent::InfoServed { encrypted: false }));
    mock.close().await;
}

#[tokio::test]
async fn pairing_then_encrypted_info() {
    let mock = start(vec![]).await;
    let mut client = Client::connect(mock.addr()).await;
    client.try_pair().await.unwrap();
    let resp = client.call(Request::new("GET", "/info", "RTSP/1.0")).await;
    assert_eq!(resp.status, 200);
    let info = from_bplist(&resp.body).unwrap();
    assert_eq!(info.get("name").and_then(Value::as_str), Some("Kitchen"));
    let events = mock.events();
    let paired = events.iter().position(|e| *e == MockEvent::Paired).unwrap();
    let info_at = events
        .iter()
        .position(|e| *e == MockEvent::InfoServed { encrypted: true })
        .unwrap();
    assert!(paired < info_at);
    mock.close().await;
}

#[tokio::test]
async fn first_setup_gives_an_event_port_and_the_event_channel_works() {
    let mock = start(vec![]).await;
    let s = stream(&mock, true).await;
    let timing_port = s.timing.local_addr().unwrap().port();
    assert!(mock.events().contains(&MockEvent::Setup1 { timing_port }));

    // The sender reverses the event keys (§2.2 step 6): it writes with Read and reads with Write.
    let keys = derive_pair(
        s.key.as_ref().unwrap(),
        EVENTS_SALT,
        EVENTS_READ,
        EVENTS_WRITE,
    );
    let mut events = TcpStream::connect(("127.0.0.1", s.event_port))
        .await
        .unwrap();
    mock.wait_for(|e| *e == MockEvent::EventChannelConnected, WAIT)
        .await
        .unwrap();

    let mut framed = FramedSession::new(keys);
    let answer = async {
        let mut buf = vec![0u8; 4096];
        let mut plain = Vec::new();
        let req = loop {
            let n = events.read(&mut buf).await.unwrap();
            assert!(n > 0);
            framed.push(&buf[..n]);
            plain.extend(framed.open_available().unwrap());
            if let Some((req, _)) = parse_request(&plain).unwrap() {
                break req;
            }
        };
        let resp = Response::new("RTSP/1.0", 200, "OK")
            .with_header("CSeq", req.header("CSeq").unwrap())
            .with_header("Content-Length", 0);
        events
            .write_all(&framed.seal(&resp.encode()))
            .await
            .unwrap();
        req
    };
    let (status, req) = tokio::join!(mock.send_event(), answer);
    assert_eq!(status.unwrap(), 200);
    assert_eq!(req.method, "POST");
    mock.close().await;
    drop(s.client);
}

#[tokio::test]
async fn second_setup_gives_both_ports_and_records_the_stream() {
    let mock = start(vec![]).await;
    let s = stream(&mock, false).await;
    assert_ne!(s.data_addr.port(), 0);
    assert_ne!(s.mock_control.port(), 0);
    assert_ne!(s.data_addr.port(), s.mock_control.port());
    assert!(mock.events().contains(&MockEvent::Setup2 {
        ct: 1,
        audio_format: 0x800,
        spf: 352,
        shk_len: 32
    }));
    mock.close().await;
}

#[tokio::test]
async fn audio_is_decrypted_in_order_and_a_bad_tag_is_flagged() {
    let mock = start(vec![]).await;
    let s = stream(&mock, false).await;
    for seq in 1..=3u16 {
        let payload = vec![seq as u8; 1408];
        s.audio
            .send_to(
                &audio_packet(&s.shk, u64::from(seq), seq, &payload),
                s.data_addr,
            )
            .await
            .unwrap();
    }
    let mut bad = audio_packet(&s.shk, 4, 4, &[4u8; 1408]);
    bad[100] ^= 1;
    s.audio.send_to(&bad, s.data_addr).await.unwrap();
    mock.wait_for(|e| *e == MockEvent::BadAudio, WAIT)
        .await
        .unwrap();

    let audio = mock.audio();
    assert_eq!(
        audio.iter().map(|(seq, _)| *seq).collect::<Vec<_>>(),
        vec![1, 2, 3]
    );
    assert_eq!(audio[1].1, vec![2u8; 1408]);
    assert!(mock.events().contains(&MockEvent::Audio {
        seq: 1,
        timestamp: 352,
        first: true
    }));
    mock.close().await;
}

#[tokio::test]
async fn volume_record_flush_feedback_and_teardown_are_recorded() {
    let mock = start(vec![]).await;
    let mut s = stream(&mock, true).await;
    let uri = "rtsp://127.0.0.1/1234";
    let c = &mut s.client;
    let resp = c
        .call(
            Request::new("SET_PARAMETER", uri, "RTSP/1.0")
                .with_body("text/parameters", b"volume: -15.000000\r\n".to_vec()),
        )
        .await;
    assert_eq!(resp.status, 200);
    assert_eq!(
        c.call(Request::new("RECORD", uri, "RTSP/1.0")).await.status,
        200
    );
    let flush = Request::new("FLUSH", uri, "RTSP/1.0")
        .with_header("Range", "npt=0-")
        .with_header("RTP-Info", "seq=1234;rtptime=5678");
    assert_eq!(c.call(flush).await.status, 200);
    assert_eq!(
        c.call(Request::new("POST", "/feedback", "RTSP/1.0"))
            .await
            .status,
        200
    );
    assert_eq!(
        c.call(Request::new("TEARDOWN", uri, "RTSP/1.0"))
            .await
            .status,
        200
    );

    let events = mock.events();
    for expected in [
        MockEvent::Volume(-15.0),
        MockEvent::Record,
        MockEvent::Flush {
            seq: 1234,
            rtptime: 5678,
        },
        MockEvent::Feedback,
        MockEvent::Teardown,
    ] {
        assert!(events.contains(&expected), "missing {expected:?}");
    }
    mock.close().await;
}

#[tokio::test]
async fn retransmit_requests_reach_the_control_socket_and_replies_and_syncs_are_recorded() {
    let mock = start(vec![]).await;
    let s = stream(&mock, false).await;

    mock.request_retransmit(5, 3).await.unwrap();
    let (bytes, from) = recv_udp(&s.control).await;
    assert_eq!(bytes, [0x80, 0xD5, 0x00, 0x01, 0x00, 0x05, 0x00, 0x03]);
    assert_eq!(
        RetransmitRequest::decode(&bytes).unwrap(),
        RetransmitRequest {
            first_seq: 5,
            count: 3
        }
    );
    assert_eq!(from, s.mock_control);

    let original = audio_packet(&s.shk, 5, 5, &[5u8; 1408]);
    s.control
        .send_to(&retransmit_reply(&original), from)
        .await
        .unwrap();
    mock.wait_for(|e| *e == MockEvent::RetransmitReply { seq: 5 }, WAIT)
        .await
        .unwrap();

    let sync = SyncPacket {
        first: true,
        rtp_minus_latency: 100,
        ntp: NtpTime(1 << 32),
        rtp_now: 66_250,
    };
    s.control.send_to(&sync.encode(), from).await.unwrap();
    mock.wait_for(
        |e| {
            *e == MockEvent::Sync {
                first: true,
                rtp_now: 66_250,
            }
        },
        WAIT,
    )
    .await
    .unwrap();
    mock.close().await;
}

#[tokio::test]
async fn timing_requests_reach_the_timing_socket_and_replies_are_recorded() {
    let mock = start(vec![]).await;
    let s = stream(&mock, false).await;

    // The first request went out at once (`stream` answered it); the later ones come every second.
    let (bytes, from) = recv_udp(&s.timing).await;
    assert_eq!(bytes.len(), 32);
    assert_eq!(bytes[1], 0xD2);
    let request = TimingPacket::decode(&bytes).unwrap();
    assert!(!request.reply);
    let reply = timing_reply(&request, NtpTime(5 << 32));
    s.timing.send_to(&reply.encode(), from).await.unwrap();
    mock.wait_for(|e| *e == MockEvent::TimingReply, WAIT)
        .await
        .unwrap();

    // And one on demand.
    mock.send_timing_request().await.unwrap();
    let (bytes, _) = recv_udp(&s.timing).await;
    assert_eq!(bytes[1], 0xD2);
    mock.close().await;
}

#[tokio::test]
async fn second_setup_waits_until_the_sender_answers_a_timing_request() {
    let mock = start(vec![]).await;
    let mut client = Client::connect(mock.addr()).await;
    let timing = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let control = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let resp = client
        .call(setup1(timing.local_addr().unwrap().port()))
        .await;
    assert_eq!(resp.status, 200);
    let req = setup2(control.local_addr().unwrap().port(), &[9u8; 32]).with_header("CSeq", 99);
    client.send(&req).await;
    // No timing answer yet: the SETUP stays unanswered, as on the Master HomePod (2026-11-13).
    let early = tokio::time::timeout(Duration::from_millis(500), client.recv()).await;
    assert!(
        early.is_err(),
        "the stream SETUP was answered before any timing answer"
    );
    assert!(
        !mock
            .events()
            .iter()
            .any(|e| matches!(e, MockEvent::Setup2 { .. }))
    );
    answer_timing(&timing).await;
    let resp = client.recv().await;
    assert_eq!(resp.status, 200);
    mock.close().await;
}

#[tokio::test]
async fn refuse_pairing_gives_the_error_code() {
    let mock = start(vec![Fault::RefusePairing(2)]).await;
    let mut client = Client::connect(mock.addr()).await;
    let result = client.try_pair().await;
    assert_eq!(
        result.err(),
        Some(PairingError::Refused(ErrorCode::Authentication))
    );
    assert!(!mock.events().contains(&MockEvent::Paired));
    mock.close().await;
}

#[tokio::test]
async fn a_wrong_proof_is_refused_by_the_sender_every_time() {
    let mock = start(vec![Fault::WrongProof]).await;
    let mut client = Client::connect(mock.addr()).await;
    for _ in 0..2 {
        assert_eq!(client.try_pair().await.err(), Some(PairingError::BadProof));
    }
    assert!(!mock.events().contains(&MockEvent::Paired));
    mock.close().await;
}

#[tokio::test]
async fn a_wrong_proof_once_hits_only_the_first_pairing_of_a_connection() {
    let mock = start(vec![Fault::WrongProofOnce]).await;
    let mut client = Client::connect(mock.addr()).await;
    assert_eq!(client.try_pair().await.err(), Some(PairingError::BadProof));
    client.try_pair().await.unwrap();
    assert!(mock.events().contains(&MockEvent::Paired));
    // A new connection starts again with the fault.
    let mut other = Client::connect(mock.addr()).await;
    assert_eq!(other.try_pair().await.err(), Some(PairingError::BadProof));
    mock.close().await;
}

#[tokio::test]
async fn busy_on_setup_refuses_the_first_n_setups() {
    let mock = start(vec![Fault::BusyOnSetup(2)]).await;
    let mut client = Client::connect(mock.addr()).await;
    let statuses = [
        client.call(setup1(40_000)).await.status,
        client.call(setup1(40_000)).await.status,
        client.call(setup1(40_000)).await.status,
    ];
    assert_eq!(statuses, [453, 453, 200]);
    mock.close().await;
}

#[tokio::test]
async fn drop_after_packets_closes_the_first_session_only() {
    let mock = start(vec![Fault::DropAfterPackets(10)]).await;
    let mut s = stream(&mock, false).await;
    for seq in 1..=12u16 {
        s.audio
            .send_to(
                &audio_packet(&s.shk, u64::from(seq), seq, &[1u8; 1408]),
                s.data_addr,
            )
            .await
            .unwrap();
    }
    mock.wait_for(|e| *e == MockEvent::Dropped, WAIT)
        .await
        .unwrap();
    // TCP is closed: the next read ends the stream (or fails).
    let mut buf = [0u8; 16];
    let read = tokio::time::timeout(WAIT, s.client.stream.read(&mut buf))
        .await
        .expect("the mock kept the connection open");
    assert!(matches!(read, Ok(0) | Err(_)));
    let audio_events = |m: &MockReceiver| {
        m.events()
            .iter()
            .filter(|e| matches!(e, MockEvent::Audio { .. }))
            .count()
    };
    assert_eq!(audio_events(&mock), 10);

    // The second session is not affected.
    let s2 = stream(&mock, false).await;
    for seq in 1..=12u16 {
        s2.audio
            .send_to(
                &audio_packet(&s2.shk, u64::from(seq), seq, &[1u8; 1408]),
                s2.data_addr,
            )
            .await
            .unwrap();
    }
    for _ in 0..200 {
        if audio_events(&mock) >= 22 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert_eq!(audio_events(&mock), 22);
    mock.close().await;
}

#[tokio::test]
async fn silent_feedback_never_answers() {
    let mock = start(vec![Fault::SilentFeedback]).await;
    let mut client = Client::connect(mock.addr()).await;
    client
        .send(&Request::new("POST", "/feedback", "RTSP/1.0").with_header("CSeq", 0))
        .await;
    let mut buf = [0u8; 64];
    let waited =
        tokio::time::timeout(Duration::from_millis(400), client.stream.read(&mut buf)).await;
    assert!(waited.is_err(), "the mock answered");
    assert!(mock.events().contains(&MockEvent::Feedback));
    mock.close().await;
}

#[tokio::test]
async fn no_event_channel_refuses_the_first_sessions_event_port_only() {
    let mock = start(vec![Fault::NoEventChannel]).await;
    let first = stream(&mock, false).await;
    assert!(
        TcpStream::connect(("127.0.0.1", first.event_port))
            .await
            .is_err()
    );
    let second = stream(&mock, false).await;
    assert!(
        TcpStream::connect(("127.0.0.1", second.event_port))
            .await
            .is_ok()
    );
    mock.wait_for(|e| *e == MockEvent::EventChannelConnected, WAIT)
        .await
        .unwrap();
    mock.close().await;
}

#[tokio::test]
async fn slow_responses_wait() {
    let mock = start(vec![Fault::SlowResponses(Duration::from_millis(300))]).await;
    let mut client = Client::connect(mock.addr()).await;
    let started = Instant::now();
    let resp = client.call(Request::new("GET", "/info", "RTSP/1.0")).await;
    assert_eq!(resp.status, 200);
    assert!(started.elapsed() >= Duration::from_millis(300));
    // Faults can be changed while running.
    mock.set_faults(vec![]);
    let started = Instant::now();
    client.call(Request::new("GET", "/info", "RTSP/1.0")).await;
    assert!(started.elapsed() < Duration::from_millis(250));
    mock.close().await;
}

fn json(text: &str) -> serde_json::Value {
    serde_json::from_str(text).unwrap()
}

#[test]
fn every_event_is_one_json_line() {
    let line = MockEvent::Flush { seq: 1, rtptime: 2 }.to_json_line();
    assert_eq!(
        json(&line),
        json(r#"{"event":"flush","seq":1,"rtptime":2}"#)
    );
    assert_eq!(
        json(&MockEvent::Paired.to_json_line()),
        json(r#"{"event":"paired"}"#)
    );
    assert!(!MockEvent::Volume(-15.0).to_json_line().contains('\n'));
}

#[test]
fn the_binary_listens_prints_events_and_stops_on_sigterm() {
    let exe = env!("CARGO_BIN_EXE_mock-airplay");
    let mut child = std::process::Command::new(exe)
        .args(["--name", "Binary", "--fault", "wrong-proof-once"])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let stdout = child.stdout.take().unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            if tx.send(line).is_err() {
                break;
            }
        }
    });
    let next = || rx.recv_timeout(Duration::from_secs(3)).expect("no line");

    let listening = next();
    let addr = listening
        .strip_prefix("LISTENING ")
        .expect("first line is LISTENING")
        .to_string();
    assert!(addr.starts_with("127.0.0.1:"), "{addr}");

    let mut tcp = std::net::TcpStream::connect(&addr).unwrap();
    tcp.write_all(b"GET /info RTSP/1.0\r\nCSeq: 0\r\n\r\n")
        .unwrap();
    let mut head = [0u8; 12];
    tcp.read_exact(&mut head).unwrap();
    assert_eq!(&head, b"RTSP/1.0 200");
    assert_eq!(json(&next()), json(r#"{"event":"connected"}"#));
    assert_eq!(
        json(&next()),
        json(r#"{"event":"info_served","encrypted":false}"#)
    );

    let pid = child.id().to_string();
    let status = std::process::Command::new("/bin/kill")
        .args(["-TERM", &pid])
        .status()
        .unwrap();
    assert!(status.success());
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        if child.try_wait().unwrap().is_some() {
            break;
        }
        assert!(Instant::now() < deadline, "the binary ignored SIGTERM");
        std::thread::sleep(Duration::from_millis(20));
    }
}
