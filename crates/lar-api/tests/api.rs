//! Route and server tests with a fake state source.
//!
//! Phase 0's tests, moved to the Phase 1 router by F0b. The route tests are ignored until card U2
//! (they need `Auth`, which card U1 writes) and card U2 reworks them around `FakeHub`; the server
//! tests need neither and run now.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use axum::body::{Body, to_bytes};
use axum::http::{Request, StatusCode};
use lar_api::auth::Auth;
use lar_api::{ApiState, Hub, HubError, PluginForm, PluginInfo, SaveOutcome, router, serve};
use lar_core::{MemoryKv, StateReader};
use lar_plugin_api::{ActionCall, Attributes, AutomationInfo, EntityId, RunRecord, State};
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

/// A hub that only knows states; everything else is card U2's `FakeHub`.
struct StateHub(Arc<Fake>);

#[async_trait]
impl Hub for StateHub {
    fn states(&self) -> Arc<dyn StateReader> {
        self.0.clone()
    }
    fn plugins(&self) -> Vec<PluginInfo> {
        Vec::new()
    }
    fn automations(&self) -> Vec<AutomationInfo> {
        Vec::new()
    }
    async fn runs(&self, _automation: &str) -> Vec<RunRecord> {
        Vec::new()
    }
    async fn run_automation(&self, id: &str) -> Result<RunRecord, HubError> {
        Err(HubError::NotFound(id.to_string()))
    }
    async fn call(&self, call: ActionCall) -> Result<serde_json::Value, HubError> {
        Err(HubError::NotFound(format!("{}.{}", call.domain, call.name)))
    }
    fn plugin_form(&self, _domain: &str) -> Option<PluginForm> {
        None
    }
    async fn save_plugin_form(
        &self,
        _domain: &str,
        _values: serde_json::Map<String, serde_json::Value>,
    ) -> Result<SaveOutcome, Vec<String>> {
        Err(vec!["not supported".into()])
    }
    async fn save_plugin_text(
        &self,
        _domain: &str,
        _text: &str,
    ) -> Result<SaveOutcome, Vec<String>> {
        Err(vec!["not supported".into()])
    }
}

fn app() -> axum::Router {
    let fake = Arc::new(Fake(vec![state("sensor.a", "1"), state("sensor.b", "2")]));
    router(ApiState {
        hub: Arc::new(StateHub(fake)),
        auth: Auth::new(Arc::new(MemoryKv::default()), "test-token".into()),
    })
}

async fn get(path: &str) -> (StatusCode, String) {
    let req = Request::get(path).body(Body::empty()).unwrap();
    let resp = app().oneshot(req).await.unwrap();
    let status = resp.status();
    let bytes = to_bytes(resp.into_body(), 1 << 20).await.unwrap();
    (status, String::from_utf8(bytes.to_vec()).unwrap())
}

#[tokio::test]
#[ignore = "until card U2"]
async fn api_root() {
    let (s, b) = get("/api/").await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(b, r#"{"message":"API running."}"#);
}

#[tokio::test]
#[ignore = "until card U2"]
async fn one_state_exact_json() {
    let (s, b) = get("/api/states/sensor.a").await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(
        b,
        r#"{"entity_id":"sensor.a","state":"1","attributes":{"unit":"C"},"last_changed":"2026-01-02T03:04:05Z","last_updated":"2026-01-02T03:04:05Z"}"#
    );
}

#[tokio::test]
#[ignore = "until card U2"]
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
#[ignore = "until card U2"]
async fn missing_entity_is_404() {
    let (s, b) = get("/api/states/sensor.nope").await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    assert_eq!(b, r#"{"message":"Entity not found."}"#);
}

#[tokio::test]
#[ignore = "until card U2"]
async fn unknown_route_is_404() {
    for path in ["/", "/api/nope", "/api/states/a/b"] {
        let (s, b) = get(path).await;
        assert_eq!(s, StatusCode::NOT_FOUND, "{path}");
        assert_eq!(b, r#"{"message":"Not found."}"#, "{path}");
    }
}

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
