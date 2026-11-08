//! Route and server tests with a fake state source.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use axum::body::{Body, to_bytes};
use axum::http::{Request, StatusCode};
use lar_api::{ApiError, router, serve};
use lar_core::StateReader;
use lar_plugin_api::{Attributes, EntityId, State};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio_util::sync::CancellationToken;
use tower::ServiceExt;

struct Fake(Vec<Arc<State>>);

impl StateReader for Fake {
    fn get(&self, id: &str) -> Option<Arc<State>> {
        self.0.iter().find(|s| s.entity_id.as_str() == id).cloned()
    }
    fn all(&self) -> Vec<Arc<State>> {
        self.0.clone()
    }
}

fn state(id: &str, value: &str) -> Arc<State> {
    let ts: jiff::Timestamp = "2026-01-02T03:04:05Z".parse().unwrap();
    let mut attributes = Attributes::new();
    attributes.insert("unit".into(), "C".into());
    Arc::new(State {
        entity_id: EntityId::new(id).unwrap(),
        state: value.into(),
        attributes,
        last_changed: ts,
        last_updated: ts,
    })
}

fn app() -> axum::Router {
    router(Arc::new(Fake(vec![
        state("sensor.a", "1"),
        state("sensor.b", "2"),
    ])))
}

async fn get(path: &str) -> (StatusCode, String) {
    let req = Request::get(path).body(Body::empty()).unwrap();
    let resp = app().oneshot(req).await.unwrap();
    let status = resp.status();
    let bytes = to_bytes(resp.into_body(), 1 << 20).await.unwrap();
    (status, String::from_utf8(bytes.to_vec()).unwrap())
}

#[tokio::test]
async fn api_root() {
    let (s, b) = get("/api/").await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(b, r#"{"message":"API running."}"#);
}

#[tokio::test]
async fn one_state_exact_json() {
    let (s, b) = get("/api/states/sensor.a").await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(
        b,
        r#"{"entity_id":"sensor.a","state":"1","attributes":{"unit":"C"},"last_changed":"2026-01-02T03:04:05Z","last_updated":"2026-01-02T03:04:05Z"}"#
    );
}

#[tokio::test]
async fn all_states_in_order() {
    let (s, b) = get("/api/states").await;
    assert_eq!(s, StatusCode::OK);
    let v: serde_json::Value = serde_json::from_str(&b).unwrap();
    let ids: Vec<_> = v
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["entity_id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["sensor.a", "sensor.b"]);
    for key in ["state", "attributes", "last_changed", "last_updated"] {
        assert!(v[0].get(key).is_some(), "missing {key}");
    }
}

#[tokio::test]
async fn missing_entity_is_404() {
    let (s, b) = get("/api/states/sensor.nope").await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    assert_eq!(b, r#"{"message":"Entity not found."}"#);
}

#[tokio::test]
async fn unknown_route_is_404() {
    for path in ["/", "/api/nope", "/api/states/a/b"] {
        let (s, b) = get(path).await;
        assert_eq!(s, StatusCode::NOT_FOUND, "{path}");
        assert_eq!(b, r#"{"message":"Not found."}"#, "{path}");
    }
}

#[tokio::test]
async fn serve_refuses_non_loopback() {
    for addr in ["0.0.0.0:0", "192.168.1.10:0"] {
        let addr: SocketAddr = addr.parse().unwrap();
        let r = serve(addr, app(), CancellationToken::new()).await;
        assert!(matches!(r, Err(ApiError::NotLoopback(a)) if a == addr));
    }
}

#[tokio::test]
async fn serve_answers_and_stops_on_cancel() {
    let cancel = CancellationToken::new();
    let server = serve("127.0.0.1:0".parse().unwrap(), app(), cancel.clone())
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
