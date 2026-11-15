//! Card WS (D110): web sessions that survive restarts, stored as SHA-256 digests in kv.
//!
//! A "restart" is a new `Auth` built on the same `MemoryKv`. Time moves by changing a shared
//! counter that the replaceable clock reads. Logging in needs the login pages, so the whole file
//! needs the `ui` feature.
#![cfg(feature = "ui")]

use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};

use async_trait::async_trait;
use axum::Router;
use axum::body::{Body, to_bytes};
use axum::extract::{ConnectInfo, Extension};
use axum::http::{HeaderMap, Request, StatusCode};
use axum::middleware::from_fn_with_state;
use axum::routing::get;
use lar_api::auth::{Auth, Session, require_auth, routes};
use lar_api::{ApiState, Hub, HubError, PluginForm, PluginInfo, SaveOutcome};
use lar_core::{MemoryKv, StateReader};
use lar_plugin_api::{ActionCall, AutomationInfo, RunRecord};
use tower::ServiceExt;

const TOKEN: &str = "test-token";
const PASSWORD: &str = "correct-horse-battery";
const DAY: i64 = 24 * 3600;
/// An arbitrary start time (2026-11-14, in Unix seconds).
const START: i64 = 1_794_000_000;

/// A hub that knows nothing; auth never asks it anything.
struct NullHub;

struct NoStates;
impl StateReader for NoStates {
    fn get(&self, _id: &str) -> Option<Arc<lar_plugin_api::State>> {
        None
    }
    fn all(&self) -> Vec<Arc<lar_plugin_api::State>> {
        Vec::new()
    }
}

#[async_trait]
impl Hub for NullHub {
    fn states(&self) -> Arc<dyn StateReader> {
        Arc::new(NoStates)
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
        Err(HubError::NotFound(call.name))
    }
    fn plugin_form(&self, _domain: &str) -> Option<PluginForm> {
        None
    }
    async fn save_plugin_form(
        &self,
        _domain: &str,
        _values: serde_json::Map<String, serde_json::Value>,
    ) -> Result<SaveOutcome, Vec<String>> {
        Err(vec!["unsupported".into()])
    }
    async fn save_plugin_text(
        &self,
        _domain: &str,
        _text: &str,
    ) -> Result<SaveOutcome, Vec<String>> {
        Err(vec!["unsupported".into()])
    }
}

/// Shows the session's CSRF token.
async fn page(Extension(session): Extension<Session>) -> String {
    format!("csrf={}", session.csrf)
}

struct App {
    router: Router,
    kv: Arc<MemoryKv>,
    auth: Arc<Auth>,
    /// The fake wall clock, in Unix seconds, shared by every `Auth` the test builds.
    clock: Arc<AtomicI64>,
}

fn build(kv: Arc<MemoryKv>, clock: Arc<AtomicI64>) -> App {
    let reader = clock.clone();
    let auth = Auth::with_clock(
        kv.clone(),
        TOKEN.into(),
        Arc::new(move || {
            jiff::Timestamp::from_second(reader.load(Ordering::SeqCst)).expect("a valid time")
        }),
    );
    let state = ApiState {
        hub: Arc::new(NullHub),
        auth: auth.clone(),
    };
    let protected = Router::new()
        .route("/ui/", get(page))
        .route_layer(from_fn_with_state(state.clone(), require_auth));
    let router = Router::new()
        .merge(routes())
        .merge(protected)
        .with_state(state);
    App {
        router,
        kv,
        auth,
        clock,
    }
}

fn app() -> App {
    build(
        Arc::new(MemoryKv::default()),
        Arc::new(AtomicI64::new(START)),
    )
}

/// The same kv and clock under a new `Auth`, like a restart of the service.
fn restart(old: &App) -> App {
    build(old.kv.clone(), old.clock.clone())
}

fn advance(app: &App, secs: i64) {
    app.clock.fetch_add(secs, Ordering::SeqCst);
}

struct Resp {
    status: StatusCode,
    headers: HeaderMap,
    body: String,
}

impl Resp {
    fn cookie(&self) -> String {
        let set = self.headers.get("set-cookie").expect("a Set-Cookie header");
        set.to_str().unwrap().split(';').next().unwrap().to_string()
    }

    fn set_cookie(&self) -> Option<String> {
        self.headers
            .get("set-cookie")
            .map(|v| v.to_str().unwrap().to_string())
    }

    fn location(&self) -> String {
        self.headers["location"].to_str().unwrap().to_string()
    }
}

fn loopback() -> SocketAddr {
    "127.0.0.1:50000".parse().unwrap()
}

async fn send(app: &App, method: &str, path: &str, headers: &[(&str, &str)], body: &str) -> Resp {
    let mut builder = Request::builder()
        .method(method)
        .uri(path)
        .header("host", "lar.local:8123");
    for (k, v) in headers {
        builder = builder.header(*k, *v);
    }
    if method == "POST" {
        builder = builder.header("content-type", "application/x-www-form-urlencoded");
    }
    let mut request = builder.body(Body::from(body.to_string())).unwrap();
    request.extensions_mut().insert(ConnectInfo(loopback()));
    let response = app.router.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let headers = response.headers().clone();
    let bytes = to_bytes(response.into_body(), 1 << 20).await.unwrap();
    Resp {
        status,
        headers,
        body: String::from_utf8_lossy(&bytes).into_owned(),
    }
}

async fn get_ui(app: &App, cookie: &str) -> Resp {
    send(app, "GET", "/ui/", &[("cookie", cookie)], "").await
}

/// Sets the first password through the token route.
async fn set_password(app: &App) {
    let r = send(
        app,
        "POST",
        "/api/lar/password",
        &[("authorization", &format!("Bearer {TOKEN}"))],
        &format!(r#"{{"password":"{PASSWORD}"}}"#),
    )
    .await;
    assert_eq!(r.status, StatusCode::NO_CONTENT);
}

/// Logs in and returns the `lar_session=<id>` cookie.
async fn login(app: &App) -> String {
    let r = send(
        app,
        "POST",
        "/login",
        &[],
        &format!("password={PASSWORD}&next=%2Fui%2F"),
    )
    .await;
    assert_eq!(r.status, StatusCode::SEE_OTHER);
    r.cookie()
}

/// The stored sessions, parsed; an empty map when the key is missing.
fn stored(kv: &MemoryKv) -> serde_json::Map<String, serde_json::Value> {
    match kv.snapshot().get("web_sessions") {
        Some(bytes) => serde_json::from_slice(bytes).expect("stored sessions are JSON"),
        None => serde_json::Map::new(),
    }
}

#[tokio::test]
async fn session_and_csrf_token_survive_a_restart() {
    let app = app();
    set_password(&app).await;
    let cookie = login(&app).await;
    let before = get_ui(&app, &cookie).await;
    assert_eq!(before.status, StatusCode::OK);

    let restarted = restart(&app);
    let after = get_ui(&restarted, &cookie).await;
    assert_eq!(after.status, StatusCode::OK);
    assert_eq!(after.body, before.body);
    assert!(after.body.len() > "csrf=".len());
}

#[tokio::test]
async fn keys_are_digests_and_the_id_is_never_stored() {
    let app = app();
    set_password(&app).await;
    let cookie = login(&app).await;
    let id = cookie.strip_prefix("lar_session=").unwrap();
    assert!(!id.is_empty());

    let map = stored(&app.kv);
    assert_eq!(map.len(), 1);
    for (key, value) in &map {
        assert_eq!(key.len(), 64, "{key}");
        assert!(key.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')));
        assert!(value["csrf"].is_string());
        assert!(value["expires"].is_i64() && value["created"].is_i64());
    }
    let raw = String::from_utf8(app.kv.snapshot()["web_sessions"].clone()).unwrap();
    assert!(!raw.contains(id));
}

#[tokio::test]
async fn a_session_is_refused_after_366_days_and_its_entry_is_dropped() {
    let app = app();
    set_password(&app).await;
    let cookie = login(&app).await;
    assert_eq!(stored(&app.kv).len(), 1);

    advance(&app, 366 * DAY);
    let r = get_ui(&app, &cookie).await;
    assert_eq!(r.status, StatusCode::SEE_OTHER);
    assert_eq!(r.location(), "/login?next=/ui/");
    assert!(stored(&app.kv).is_empty());
}

#[tokio::test]
async fn a_session_is_renewed_under_335_days_left_and_only_then() {
    let app = app();
    set_password(&app).await;
    let cookie = login(&app).await;

    // 10 days in: 355 days left, so nothing changes and nothing is written.
    advance(&app, 10 * DAY);
    let kv_before = app.kv.snapshot();
    let r = get_ui(&app, &cookie).await;
    assert_eq!(r.status, StatusCode::OK);
    assert!(r.set_cookie().is_none());
    assert_eq!(app.kv.snapshot(), kv_before);

    // 31 days in: 334 days left, so it renews to 365 days from now with a fresh cookie.
    advance(&app, 21 * DAY);
    let now = app.clock.load(Ordering::SeqCst);
    let r = get_ui(&app, &cookie).await;
    assert_eq!(r.status, StatusCode::OK);
    let set = r.set_cookie().expect("a renewed cookie");
    assert!(set.starts_with(&format!("{cookie};")), "{set}");
    for part in ["HttpOnly", "SameSite=Lax", "Path=/", "Max-Age=31536000"] {
        assert!(set.contains(part), "{set}");
    }
    let map = stored(&app.kv);
    let entry = map.values().next().unwrap();
    assert_eq!(entry["expires"].as_i64(), Some(now + 365 * DAY));
    assert_eq!(entry["created"].as_i64(), Some(START));
}

#[tokio::test]
async fn logout_removes_the_entry_for_good() {
    let app = app();
    set_password(&app).await;
    let cookie = login(&app).await;
    assert_eq!(stored(&app.kv).len(), 1);

    let r = send(&app, "POST", "/logout", &[("cookie", &cookie)], "").await;
    assert_eq!(r.status, StatusCode::SEE_OTHER);
    assert!(stored(&app.kv).is_empty());

    let restarted = restart(&app);
    let r = get_ui(&restarted, &cookie).await;
    assert_eq!(r.status, StatusCode::SEE_OTHER);
    assert_eq!(r.location(), "/login?next=/ui/");
}

#[tokio::test]
async fn at_most_32_sessions_and_the_oldest_goes_first() {
    let app = app();
    set_password(&app).await;
    let mut cookies = Vec::new();
    for _ in 0..33 {
        // One second apart, so "oldest" is well defined.
        advance(&app, 1);
        cookies.push(login(&app).await);
    }
    assert_eq!(stored(&app.kv).len(), 32);
    assert_eq!(
        get_ui(&app, &cookies[0]).await.status,
        StatusCode::SEE_OTHER
    );
    assert_eq!(get_ui(&app, &cookies[1]).await.status, StatusCode::OK);
    assert_eq!(get_ui(&app, &cookies[32]).await.status, StatusCode::OK);
}

#[tokio::test]
async fn a_stored_value_that_is_not_json_means_no_sessions() {
    use lar_core::Kv;
    let app = app();
    app.kv.put("web_sessions", b"this is {not json".to_vec());

    // A cookie from nowhere is refused; nothing panics.
    let r = get_ui(&app, "lar_session=abc").await;
    assert_eq!(r.status, StatusCode::SEE_OTHER);

    set_password(&app).await;
    let cookie = login(&app).await;
    assert_eq!(get_ui(&app, &cookie).await.status, StatusCode::OK);
    assert_eq!(stored(&app.kv).len(), 1);
}

#[tokio::test]
async fn debug_output_shows_no_session_id_or_csrf_token() {
    let app = app();
    set_password(&app).await;
    let cookie = login(&app).await;
    let id = cookie.strip_prefix("lar_session=").unwrap();
    let csrf = get_ui(&app, &cookie).await.body;
    let csrf = csrf.strip_prefix("csrf=").unwrap();
    let shown = format!("{:?}", app.auth);
    assert!(!shown.contains(id));
    assert!(!shown.contains(csrf));
    assert!(!shown.contains(TOKEN));
}
