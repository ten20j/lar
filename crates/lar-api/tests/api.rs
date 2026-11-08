//! Route and server tests with a fake state source.
//!
//! Phase 0's tests on the Phase 1 router, built on `FakeHub` (feature `testing`); the server tests
//! at the bottom need no hub.

use std::net::SocketAddr;
use std::time::Duration;

use lar_api::serve;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio_util::sync::CancellationToken;

#[cfg(feature = "testing")]
#[path = "api/routes.rs"]
mod routes;

#[tokio::test]
async fn serve_accepts_non_loopback_addresses() {
    // D7: the API may listen on the LAN. It only warns.
    let addr: SocketAddr = "0.0.0.0:0".parse().unwrap();
    let cancel = CancellationToken::new();
    let server = serve(addr, plain_router(), cancel.clone()).await.unwrap();
    cancel.cancel();
    tokio::time::timeout(Duration::from_secs(2), server.wait())
        .await
        .expect("server stops after cancel");
}

/// A router with one open route, so the server tests need no hub.
fn plain_router() -> axum::Router {
    axum::Router::new().route(
        "/api/",
        axum::routing::get(|| async { r#"{"message":"API running."}"# }),
    )
}

#[tokio::test]
async fn serve_answers_and_stops_on_cancel() {
    let cancel = CancellationToken::new();
    let server = serve(
        "127.0.0.1:0".parse().unwrap(),
        plain_router(),
        cancel.clone(),
    )
    .await
    .unwrap();
    assert_ne!(server.local_addr.port(), 0);

    let mut sock = TcpStream::connect(server.local_addr).await.unwrap();
    sock.write_all(b"GET /api/ HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n")
        .await
        .unwrap();
    let mut reply = String::new();
    sock.read_to_string(&mut reply).await.unwrap();
    assert!(reply.starts_with("HTTP/1.1 200"), "{reply}");
    assert!(reply.ends_with(r#"{"message":"API running."}"#), "{reply}");

    cancel.cancel();
    tokio::time::timeout(Duration::from_secs(2), server.wait())
        .await
        .expect("server stops after cancel");
}
