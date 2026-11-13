//! Tests for the connection, against a scripted speaker built from the lar-hap server side
//! and the RTSP codec.

use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use lar_airplay::conn::{ConnTiming, Connection, SenderIds};
use lar_airplay::consts::{CONTROL_READ, CONTROL_SALT, CONTROL_WRITE};
use lar_airplay::rtsp::{Request, Response, parse_request, parse_response};
use lar_airplay::{AirPlayError, plist};
use lar_hap::cipher::FramedSession;
use lar_hap::kdf::derive_pair;
use lar_hap::pairing::{TRANSIENT_PIN, TransientServer};
use lar_hap::tlv8::{Tlv8, tag};
use lar_hap::{FixedRandom, SessionKey, SystemRandom};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, DuplexStream, duplex};

/// What the scripted speaker does.
#[derive(Clone, Default)]
struct Cfg {
    /// Answer this many M1s with Error 0x02.
    refuse: u32,
    /// Use the wrong PIN for this many M1s.
    wrong_pin: u32,
    /// Write answers in pieces of this size.
    chunk: Option<usize>,
    /// Add 3,000 bytes to the /info plist.
    big_info: bool,
    /// Answer these methods with these statuses.
    status: Vec<(&'static str, u16)>,
}

/// What the speaker saw.
#[derive(Default)]
struct Seen {
    requests: Vec<Request>,
    key: Option<SessionKey>,
}

type Shared = Arc<Mutex<Seen>>;

fn addrs() -> (SocketAddr, SocketAddr) {
    (
        "192.168.1.2:50000".parse().unwrap(),
        "192.168.1.3:7000".parse().unwrap(),
    )
}

fn ids() -> SenderIds {
    SenderIds::random(&FixedRandom::new(1))
}

fn info_plist(big: bool) -> Vec<u8> {
    let mut pairs = vec![
        ("model", plist::Value::String("AudioAccessory5,1".into())),
        ("sourceVersion", plist::Value::String("1005.13.2".into())),
    ];
    if big {
        pairs.push(("blob", plist::Value::Data(vec![7u8; 3000])));
    }
    plist::to_bplist(&plist::Value::dict(pairs))
}

fn reply(req: &Request, status: u16, body: Vec<u8>) -> Response {
    let mut r = Response::new(
        &req.protocol,
        status,
        if status == 200 { "OK" } else { "No" },
    );
    if let Some(c) = req.header("CSeq") {
        r = r.with_header("CSeq", c);
    }
    if body.is_empty() {
        r
    } else {
        r.with_body("application/octet-stream", body)
    }
}

/// The scripted speaker. Runs until the other end closes.
async fn speaker<S: AsyncRead + AsyncWrite + Unpin>(mut s: S, cfg: Cfg, seen: Shared) {
    let rng = FixedRandom::new(9);
    let mut framed: Option<FramedSession> = None;
    let mut buf = Vec::new();
    let mut m1s = 0u32;
    let mut server: Option<TransientServer> = None;
    loop {
        let req = loop {
            if let Ok(Some((r, used))) = parse_request(&buf) {
                buf.drain(..used);
                break r;
            }
            let mut chunk = [0u8; 2048];
            let n = s.read(&mut chunk).await.unwrap_or(0);
            if n == 0 {
                return;
            }
            match framed.as_mut() {
                Some(f) => {
                    f.push(&chunk[..n]);
                    buf.extend(f.open_available().unwrap());
                }
                None => buf.extend_from_slice(&chunk[..n]),
            }
        };
        seen.lock().unwrap().requests.push(req.clone());
        let mut new_key = None;
        let resp = match (req.method.as_str(), req.uri.as_str()) {
            ("POST", "/pair-pin-start") => reply(&req, 200, vec![]),
            ("POST", "/pair-setup") => {
                if Tlv8::decode(&req.body).ok().and_then(|t| t.state()) == Some(1) {
                    m1s += 1;
                    if m1s <= cfg.refuse {
                        let t = Tlv8::new().with(tag::STATE, [2]).with(tag::ERROR, [2]);
                        reply(&req, 200, t.encode())
                    } else {
                        let pin = if m1s <= cfg.wrong_pin {
                            "0000"
                        } else {
                            TRANSIENT_PIN
                        };
                        let mut sv = TransientServer::new(pin);
                        let m2 = sv.m2(&req.body, &rng).unwrap();
                        server = Some(sv);
                        reply(&req, 200, m2)
                    }
                } else {
                    let (m4, k) = server.take().unwrap().m4(&req.body);
                    new_key = k;
                    reply(&req, 200, m4)
                }
            }
            ("GET", "/info") => reply(&req, 200, info_plist(cfg.big_info)),
            (m, _) => match cfg.status.iter().find(|(x, _)| *x == m) {
                Some((_, st)) => reply(&req, *st, vec![]),
                None => reply(&req, 404, vec![]),
            },
        };
        // Recorded before the write: the sender may finish pairing before this task runs again.
        if let Some(k) = &new_key {
            seen.lock().unwrap().key = Some(k.clone());
        }
        let bytes = resp.encode();
        let wire = match framed.as_mut() {
            Some(f) => f.seal(&bytes),
            None => bytes,
        };
        for piece in wire.chunks(cfg.chunk.unwrap_or(usize::MAX)) {
            if s.write_all(piece).await.is_err() {
                return;
            }
            tokio::task::yield_now().await;
        }
        if let Some(k) = new_key {
            // The speaker's write key is the sender's read key.
            framed = Some(FramedSession::new(derive_pair(
                &k,
                CONTROL_SALT,
                CONTROL_READ,
                CONTROL_WRITE,
            )));
        }
    }
}

fn start(cfg: Cfg, timing: ConnTiming) -> (Connection<DuplexStream>, Shared) {
    let (a, b) = duplex(1 << 16);
    let seen = Shared::default();
    tokio::spawn(speaker(b, cfg, seen.clone()));
    let (local, peer) = addrs();
    (Connection::from_stream(a, local, peer, ids(), timing), seen)
}

fn rng() -> Arc<FixedRandom> {
    Arc::new(FixedRandom::new(3))
}

fn count(seen: &Shared, method: &str, uri: &str) -> usize {
    let s = seen.lock().unwrap();
    s.requests
        .iter()
        .filter(|r| r.method == method && r.uri == uri)
        .count()
}

fn model(v: &plist::Value) -> Option<&str> {
    v.get("model").and_then(|m| m.as_str())
}

#[tokio::test]
async fn connect_and_plain_info() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let (s, _) = listener.accept().await.unwrap();
        speaker(s, Cfg::default(), Shared::default()).await;
    });
    let mut c = Connection::connect(addr, ids(), ConnTiming::default())
        .await
        .unwrap();
    assert_eq!(c.peer_addr(), addr);
    assert!(c.event_keys().is_none());
    let info = c.info().await.unwrap();
    assert_eq!(model(&info), Some("AudioAccessory5,1"));
    c.close().await;
}

#[tokio::test]
async fn connect_to_nothing_is_unreachable() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    drop(listener);
    let r = Connection::connect(addr, ids(), ConnTiming::default()).await;
    assert!(matches!(r, Err(AirPlayError::Unreachable(_))));
}

#[tokio::test]
async fn pair_transient_then_encrypted_info() {
    let (mut c, seen) = start(Cfg::default(), ConnTiming::default());
    c.pair_transient(rng()).await.unwrap();
    {
        let s = seen.lock().unwrap();
        assert_eq!(s.requests.len(), 3);
        assert_eq!(s.requests[0].uri, "/pair-pin-start");
        assert_eq!(s.requests[1].uri, "/pair-setup");
        assert_eq!(s.requests[2].uri, "/pair-setup");
        for r in &s.requests {
            assert_eq!(r.method, "POST");
            assert_eq!(r.protocol, "HTTP/1.1");
            assert_eq!(r.header("User-Agent"), Some("AirPlay/320.20"));
            assert_eq!(r.header("X-Apple-HKP"), Some("4"));
            assert_eq!(r.header("Content-Type"), Some("application/octet-stream"));
        }
    }
    // The speaker only parses what it decrypts, so this proves both directions.
    let info = c.info().await.unwrap();
    assert_eq!(model(&info), Some("AudioAccessory5,1"));
}

#[tokio::test]
async fn every_request_carries_the_sender_headers() {
    let (mut c, seen) = start(Cfg::default(), ConnTiming::default());
    for _ in 0..3 {
        c.info().await.unwrap();
    }
    let s = seen.lock().unwrap();
    let dacp = c.ids().dacp_id.clone();
    assert_eq!(dacp.len(), 16);
    assert!(dacp.chars().all(|ch| ch.is_ascii_hexdigit()));
    for (i, r) in s.requests.iter().enumerate() {
        assert_eq!(r.protocol, "RTSP/1.0");
        assert_eq!(r.header("CSeq"), Some(i.to_string().as_str()));
        assert_eq!(r.header("User-Agent"), Some("AirPlay/550.10"));
        assert_eq!(r.header("DACP-ID"), Some(dacp.as_str()));
        assert_eq!(
            r.header("Active-Remote"),
            Some(c.ids().active_remote.to_string().as_str())
        );
        assert_eq!(r.header("Client-Instance"), Some(dacp.as_str()));
    }
    assert_eq!(s.requests.len(), 3);
    assert_eq!(
        c.uri(),
        format!("rtsp://192.168.1.2/{}", c.ids().session_id)
    );
}

#[tokio::test]
async fn refused_pairing_is_tried_twice() {
    let cfg = Cfg {
        refuse: 99,
        ..Cfg::default()
    };
    let (mut c, seen) = start(cfg, ConnTiming::default());
    let r = c.pair_transient(rng()).await;
    assert!(matches!(r, Err(AirPlayError::PairingRefused(_))), "{r:?}");
    assert_eq!(count(&seen, "POST", "/pair-pin-start"), 2);
    assert_eq!(count(&seen, "POST", "/pair-setup"), 2);
}

#[tokio::test]
async fn wrong_proof_once_then_right() {
    let cfg = Cfg {
        wrong_pin: 1,
        ..Cfg::default()
    };
    let (mut c, seen) = start(cfg, ConnTiming::default());
    c.pair_transient(rng()).await.unwrap();
    assert_eq!(count(&seen, "POST", "/pair-pin-start"), 2);
    assert_eq!(count(&seen, "POST", "/pair-setup"), 4);
    c.info().await.unwrap();
}

#[tokio::test]
async fn wrong_proof_twice_is_an_error() {
    let cfg = Cfg {
        wrong_pin: 9,
        ..Cfg::default()
    };
    let (mut c, _seen) = start(cfg, ConnTiming::default());
    let r = c.pair_transient(rng()).await;
    assert!(
        matches!(
            r,
            Err(AirPlayError::Pairing(_)) | Err(AirPlayError::PairingRefused(_))
        ),
        "{r:?}"
    );
}

#[tokio::test]
async fn busy_and_status_errors() {
    let cfg = Cfg {
        status: vec![("OPTIONS", 453), ("SETUP", 500)],
        ..Cfg::default()
    };
    let (mut c, _) = start(cfg, ConnTiming::default());
    let r = c.request(Request::new("OPTIONS", "*", "RTSP/1.0")).await;
    assert_eq!(r.unwrap_err(), AirPlayError::Busy);
    let r = c.request(Request::new("SETUP", &c.uri(), "RTSP/1.0")).await;
    assert_eq!(
        r.unwrap_err(),
        AirPlayError::Status {
            method: "SETUP".into(),
            status: 500
        }
    );
}

#[tokio::test(start_paused = true)]
async fn silence_is_a_timeout() {
    let (a, _b) = duplex(1 << 16);
    let (local, peer) = addrs();
    let mut c = Connection::from_stream(a, local, peer, ids(), ConnTiming::default());
    let started = tokio::time::Instant::now();
    let r = c.info().await;
    assert_eq!(
        r.unwrap_err(),
        AirPlayError::Timeout("response to GET".into())
    );
    assert_eq!(started.elapsed(), Duration::from_secs(4));
}

#[tokio::test]
async fn a_closed_peer_is_closed() {
    let (a, b) = duplex(1 << 16);
    drop(b);
    let (local, peer) = addrs();
    let mut c = Connection::from_stream(a, local, peer, ids(), ConnTiming::default());
    assert_eq!(c.info().await.unwrap_err(), AirPlayError::Closed);
}

#[tokio::test]
async fn a_response_in_pieces_over_several_frames() {
    let cfg = Cfg {
        chunk: Some(7),
        big_info: true,
        ..Cfg::default()
    };
    let (mut c, _) = start(cfg, ConnTiming::default());
    c.pair_transient(rng()).await.unwrap();
    let info = c.info().await.unwrap();
    assert_eq!(model(&info), Some("AudioAccessory5,1"));
    let blob = info.get("blob").and_then(|b| b.as_data()).unwrap();
    assert_eq!(blob.len(), 3000);
}

#[tokio::test]
async fn a_request_from_the_speaker_is_answered() {
    let (a, mut b) = duplex(1 << 16);
    let (local, peer) = addrs();
    let mut c = Connection::from_stream(a, local, peer, ids(), ConnTiming::default());
    let speaker = tokio::spawn(async move {
        let mut buf = Vec::new();
        let mut chunk = [0u8; 1024];
        // Read our request.
        let ours = loop {
            let n = b.read(&mut chunk).await.unwrap();
            buf.extend_from_slice(&chunk[..n]);
            if let Some((r, used)) = parse_request(&buf).unwrap() {
                buf.drain(..used);
                break r;
            }
        };
        // Ask something of our own first.
        b.write_all(b"OPTIONS * RTSP/1.0\r\nCSeq: 77\r\n\r\n")
            .await
            .unwrap();
        let answer = loop {
            let n = b.read(&mut chunk).await.unwrap();
            buf.extend_from_slice(&chunk[..n]);
            if let Some((r, used)) = parse_response(&buf).unwrap() {
                buf.drain(..used);
                break r;
            }
        };
        b.write_all(&reply(&ours, 200, info_plist(false)).encode())
            .await
            .unwrap();
        answer
    });
    let info = c.info().await.unwrap();
    assert_eq!(model(&info), Some("AudioAccessory5,1"));
    let answer = speaker.await.unwrap();
    assert_eq!(answer.status, 200);
    assert_eq!(answer.header("CSeq"), Some("77"));
}

#[tokio::test]
async fn event_keys_are_the_reversed_events_pair() {
    let (mut c, seen) = start(Cfg::default(), ConnTiming::default());
    assert!(c.event_keys().is_none());
    c.pair_transient(rng()).await.unwrap();
    let k = seen.lock().unwrap().key.clone().unwrap();
    let want = derive_pair(
        &k,
        "Events-Salt",
        "Events-Read-Encryption-Key",
        "Events-Write-Encryption-Key",
    );
    assert!(c.event_keys().unwrap() == want);
}

/// Silent: connect, plain /info, pair, encrypted /info. Never starts a stream.
/// Run: AIRPLAY_HOST=<name, IP or host:port> cargo test -p lar-airplay --test conn pair_live -- --ignored --nocapture
#[tokio::test]
#[ignore = "needs a real speaker: set AIRPLAY_HOST"]
async fn pair_live() {
    use std::time::Instant;
    let host = std::env::var("AIRPLAY_HOST").expect("set AIRPLAY_HOST");
    let target = if host.contains(':') {
        host
    } else {
        format!("{host}:7000")
    };
    let addr = tokio::net::lookup_host(&target)
        .await
        .unwrap()
        .next()
        .expect("no address");
    let sys = Arc::new(SystemRandom);
    let t = Instant::now();
    let mut c = Connection::connect(addr, SenderIds::random(&*sys), ConnTiming::default())
        .await
        .unwrap();
    println!("connect: {:?}", t.elapsed());
    let t = Instant::now();
    let plain = c.info().await.unwrap();
    println!("plain /info: {:?}", t.elapsed());
    println!(
        "model {:?}, sourceVersion {:?}",
        plain.get("model").and_then(|v| v.as_str()),
        plain.get("sourceVersion").and_then(|v| v.as_str())
    );
    let t = Instant::now();
    c.pair_transient(sys).await.unwrap();
    println!("pair: {:?}", t.elapsed());
    let t = Instant::now();
    let enc = c.info().await.unwrap();
    println!("encrypted /info: {:?}", t.elapsed());
    assert_eq!(
        enc.get("model").and_then(|v| v.as_str()),
        plain.get("model").and_then(|v| v.as_str())
    );
    c.close().await;
}
