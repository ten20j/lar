//! Tests for the RTSP/HTTP message codec.

use lar_airplay::rtsp::{MAX_HEAD, Request, Response, RtspError, parse_request, parse_response};

const RESP: &[u8] = b"RTSP/1.0 200 OK\r\nCSeq: 3\r\nContent-Length: 5\r\n\r\nhello";

#[test]
fn request_encodes_to_exact_bytes() {
    let r = Request::new("SETUP", "rtsp://192.168.68.86/123", "RTSP/1.0")
        .with_header("CSeq", 3)
        .with_body("application/x-apple-binary-plist", b"12345".to_vec());
    assert_eq!(
        r.encode(),
        b"SETUP rtsp://192.168.68.86/123 RTSP/1.0\r\nCSeq: 3\r\nContent-Type: application/x-apple-binary-plist\r\nContent-Length: 5\r\n\r\n12345".to_vec()
    );
    // No body: no Content-Length.
    let r = Request::new("OPTIONS", "*", "RTSP/1.0").with_header("CSeq", 1);
    assert_eq!(
        r.encode(),
        b"OPTIONS * RTSP/1.0\r\nCSeq: 1\r\n\r\n".to_vec()
    );
}

#[test]
fn response_encodes_and_round_trips() {
    let r = Response::new("RTSP/1.0", 200, "OK")
        .with_header("CSeq", 9)
        .with_body("text/plain", b"abc".to_vec());
    let bytes = r.encode();
    let (back, used) = parse_response(&bytes).unwrap().unwrap();
    assert_eq!(used, bytes.len());
    assert_eq!(back, r.with_header("Content-Length", 3));
}

#[test]
fn parse_response_whole() {
    let (r, used) = parse_response(RESP).unwrap().unwrap();
    assert_eq!(used, RESP.len());
    assert_eq!(r.protocol, "RTSP/1.0");
    assert_eq!(r.status, 200);
    assert_eq!(r.reason, "OK");
    assert_eq!(r.body, b"hello");
}

#[test]
fn parse_response_split_over_three_calls() {
    assert_eq!(parse_response(&RESP[..10]), Ok(None));
    // Head complete, body not.
    assert_eq!(parse_response(&RESP[..RESP.len() - 2]), Ok(None));
    assert!(parse_response(RESP).unwrap().is_some());
}

#[test]
fn parse_response_two_back_to_back() {
    let mut two = RESP.to_vec();
    two.extend_from_slice(b"RTSP/1.0 404 Not Found\r\nCSeq: 4\r\n\r\n");
    let (first, used) = parse_response(&two).unwrap().unwrap();
    assert_eq!(used, RESP.len());
    assert_eq!(first.status, 200);
    let (second, used2) = parse_response(&two[used..]).unwrap().unwrap();
    assert_eq!(second.status, 404);
    assert_eq!(used + used2, two.len());
}

#[test]
fn parse_response_without_body() {
    let (r, used) = parse_response(b"RTSP/1.0 200 OK\r\nCSeq: 1\r\n\r\nextra")
        .unwrap()
        .unwrap();
    assert!(r.body.is_empty());
    assert_eq!(used, "RTSP/1.0 200 OK\r\nCSeq: 1\r\n\r\n".len());
}

#[test]
fn parse_response_limits() {
    let mut big = b"RTSP/1.0 200 OK\r\n".to_vec();
    big.extend_from_slice(format!("X-Pad: {}\r\n\r\n", "a".repeat(20 * 1024)).as_bytes());
    assert_eq!(parse_response(&big), Err(RtspError::TooLarge));
    // No terminator yet, but already over the limit.
    assert_eq!(
        parse_response(&vec![b'a'; MAX_HEAD + 1]),
        Err(RtspError::TooLarge)
    );
    let huge = format!(
        "RTSP/1.0 200 OK\r\nContent-Length: {}\r\n\r\n",
        2 * 1024 * 1024
    );
    assert_eq!(parse_response(huge.as_bytes()), Err(RtspError::TooLarge));
}

#[test]
fn parse_response_status_lines() {
    let (r, _) = parse_response(b"HTTP/1.1 200 OK\r\n\r\n").unwrap().unwrap();
    assert_eq!((r.protocol.as_str(), r.status), ("HTTP/1.1", 200));
    let (r, _) = parse_response(b"RTSP/1.0 453 Not Enough Bandwidth\r\n\r\n")
        .unwrap()
        .unwrap();
    assert_eq!(r.status, 453);
    assert_eq!(r.reason, "Not Enough Bandwidth");
    for bad in [
        &b"garbage\r\n\r\n"[..],
        b"RTSP/1.0 abc OK\r\n\r\n",
        b"FTP/1.0 200 OK\r\n\r\n",
        b"RTSP/1.0 200 OK\r\nno colon here\r\n\r\n",
        b"RTSP/1.0 200 OK\r\nContent-Length: x\r\n\r\n",
    ] {
        assert!(
            matches!(parse_response(bad), Err(RtspError::Malformed(_))),
            "{bad:?}"
        );
    }
}

#[test]
fn parse_request_event_channel() {
    let raw = b"POST /command RTSP/1.0\r\nCSeq: 0\r\nContent-Length: 4\r\n\r\nbodyNEXT";
    let (r, used) = parse_request(raw).unwrap().unwrap();
    assert_eq!(r.method, "POST");
    assert_eq!(r.uri, "/command");
    assert_eq!(r.protocol, "RTSP/1.0");
    assert_eq!(r.header("CSeq"), Some("0"));
    assert_eq!(r.body, b"body");
    assert_eq!(used, raw.len() - 4);
    assert_eq!(parse_request(&raw[..20]), Ok(None));
    assert!(matches!(
        parse_request(b"POST /command\r\n\r\n"),
        Err(RtspError::Malformed(_))
    ));
}

#[test]
fn header_lookup_ignores_case() {
    let r = Request::new("GET", "/", "HTTP/1.1").with_header("CSeq", 5);
    assert_eq!(r.header("cseq"), Some("5"));
    assert_eq!(r.header("CSEQ"), Some("5"));
    assert_eq!(r.header("Other"), None);
    let (p, _) = parse_response(b"RTSP/1.0 200 OK\r\ncontent-length: 2\r\n\r\nhi")
        .unwrap()
        .unwrap();
    assert_eq!(p.header("Content-Length"), Some("2"));
    assert_eq!(p.body, b"hi");
}

#[test]
fn random_bytes_never_panic() {
    // A simple deterministic xorshift; no real randomness needed.
    let mut s = 0x1234_5678_9ABC_DEF0u64;
    for _ in 0..2000 {
        let mut buf = Vec::new();
        s ^= s << 13;
        s ^= s >> 7;
        s ^= s << 17;
        for i in 0..(s % 200) {
            buf.push((s >> (i % 56)) as u8);
        }
        let _ = parse_request(&buf);
        let _ = parse_response(&buf);
    }
}
