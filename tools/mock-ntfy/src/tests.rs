//! Raw-socket tests, so the mock needs no HTTP client dependency.

use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

use super::*;

async fn request(mock: &MockNtfy, req: &str) -> TcpStream {
    let mut s = TcpStream::connect(mock.addr()).await.unwrap();
    s.write_all(req.as_bytes()).await.unwrap();
    s
}

async fn read_until(s: &mut TcpStream, needle: &str) -> String {
    let mut got = String::new();
    let mut buf = [0u8; 4096];
    while !got.contains(needle) {
        let n = tokio::time::timeout(Duration::from_secs(3), s.read(&mut buf))
            .await
            .unwrap()
            .unwrap();
        assert!(n > 0, "closed before {needle:?}; got {got:?}");
        got.push_str(&String::from_utf8_lossy(&buf[..n]));
    }
    got
}

#[tokio::test]
async fn stream_replays_since_and_sends_keepalives() {
    let mock = MockNtfy::start_local(Duration::from_millis(30))
        .await
        .unwrap();
    let first = mock.push("t", "one");
    mock.push("t", "two");
    let mut s = request(
        &mock,
        &format!("GET /t/json?since={first} HTTP/1.1\r\nHost: x\r\n\r\n"),
    )
    .await;
    let got = read_until(&mut s, "keepalive").await;
    assert!(got.contains(r#""event":"open""#), "{got}");
    assert!(got.contains(r#""message":"two""#), "{got}");
    assert!(!got.contains(r#""message":"one""#), "{got}");
}

#[tokio::test]
async fn publish_is_recorded_and_can_fail() {
    let mock = MockNtfy::start_local(Duration::from_secs(30))
        .await
        .unwrap();
    let body = r#"{"topic":"t","message":"m"}"#;
    let req = format!(
        "POST / HTTP/1.1\r\nHost: x\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let mut s = request(&mock, &req).await;
    let ok = read_until(&mut s, r#""event":"message""#).await;
    assert!(ok.starts_with("HTTP/1.1 200"), "{ok}");
    mock.set_publish_failure(true);
    let mut s = request(&mock, &req).await;
    let failed = read_until(&mut s, "mock failure").await;
    assert!(failed.starts_with("HTTP/1.1 500"), "{failed}");
    assert_eq!(mock.publishes().len(), 2);
}
