//! Card U1: tokens, sessions, setup, lockout, Origin and CSRF checks, and the stored hash.
//!
//! The router here is built from `auth::routes()` plus a few protected routes of the test's own,
//! so these tests don't depend on the UI or the API routes (cards U2 and U3).

use std::collections::HashMap;
use std::fmt::Write as _;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use axum::Router;
use axum::body::{Body, to_bytes};
use axum::extract::{ConnectInfo, Extension, Form};
use axum::http::{HeaderMap, Request, StatusCode};
use axum::middleware::from_fn_with_state;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use lar_api::auth::{Auth, Session, check_csrf, require_auth, routes};
use lar_api::{ApiState, Hub, HubError, PluginForm, PluginInfo, SaveOutcome};
use lar_core::{MemoryKv, StateReader};
use lar_plugin_api::{ActionCall, AutomationInfo, RunRecord};
use tower::ServiceExt;

const TOKEN: &str = "test-token";
const PASSWORD: &str = "correct-horse-battery";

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

/// Shows the session's CSRF token, so tests can echo it back.
async fn page(Extension(session): Extension<Session>) -> String {
    format!("csrf={} via_token={}", session.csrf, session.via_token)
}

/// A state-changing route that checks the form's CSRF field like the UI's handlers will.
async fn act(
    Extension(session): Extension<Session>,
    Form(form): Form<HashMap<String, String>>,
) -> Response {
    match check_csrf(&session, form.get("csrf").map_or("", String::as_str)) {
        Ok(()) => "done".into_response(),
        Err(status) => status.into_response(),
    }
}

struct App {
    router: Router,
    kv: Arc<MemoryKv>,
    auth: Arc<Auth>,
}

fn app() -> App {
    let kv = Arc::new(MemoryKv::default());
    let auth = Auth::new(kv.clone(), TOKEN.into());
    let state = ApiState {
        hub: Arc::new(NullHub),
        auth: auth.clone(),
    };
    let protected = Router::new()
        .route("/ui/", get(page))
        .route("/ui/act", post(act))
        .route("/api/thing", get(page).post(act))
        .route_layer(from_fn_with_state(state.clone(), require_auth));
    let router = Router::new()
        .merge(routes())
        .merge(protected)
        .with_state(state);
    App { router, kv, auth }
}

fn loopback() -> SocketAddr {
    "127.0.0.1:50000".parse().unwrap()
}

fn lan() -> SocketAddr {
    "192.168.1.20:50000".parse().unwrap()
}

struct Resp {
    status: StatusCode,
    headers: HeaderMap,
    body: String,
}

impl Resp {
    /// The `name=value` part of the first `Set-Cookie`, ready to send back.
    fn cookie(&self) -> String {
        let set = self.headers.get("set-cookie").expect("a Set-Cookie header");
        set.to_str().unwrap().split(';').next().unwrap().to_string()
    }

    fn location(&self) -> String {
        self.headers["location"].to_str().unwrap().to_string()
    }
}

async fn send(
    app: &App,
    peer: SocketAddr,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: &str,
) -> Resp {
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
    request.extensions_mut().insert(ConnectInfo(peer));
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

async fn get_with(app: &App, path: &str, headers: &[(&str, &str)]) -> Resp {
    send(app, loopback(), "GET", path, headers, "").await
}

/// Sets the first password through the token route.
async fn set_password_via_api(app: &App, password: &str) {
    let body = format!(r#"{{"password":"{password}"}}"#);
    let r = send(
        app,
        loopback(),
        "POST",
        "/api/lar/password",
        &[("authorization", &format!("Bearer {TOKEN}"))],
        &body,
    )
    .await;
    assert_eq!(r.status, StatusCode::NO_CONTENT);
}

async fn login(app: &App, peer: SocketAddr, password: &str) -> Resp {
    send(
        app,
        peer,
        "POST",
        "/login",
        &[],
        &format!("password={password}&next=%2Fui%2F"),
    )
    .await
}

#[tokio::test]
async fn token_missing_wrong_and_right() {
    let app = app();
    let r = get_with(&app, "/api/thing", &[]).await;
    assert_eq!(r.status, StatusCode::UNAUTHORIZED);
    assert_eq!(r.body, r#"{"message":"Unauthorized"}"#);

    for bad in [
        "Bearer wrong",
        "Bearer ",
        "Bearer test-token-and-more",
        "test-token",
        "Basic dGVzdA==",
    ] {
        let r = get_with(&app, "/api/thing", &[("authorization", bad)]).await;
        assert_eq!(r.status, StatusCode::UNAUTHORIZED, "{bad}");
    }

    let r = get_with(
        &app,
        "/api/thing",
        &[("authorization", "Bearer test-token")],
    )
    .await;
    assert_eq!(r.status, StatusCode::OK);
    assert!(r.body.contains("via_token=true"));
}

#[tokio::test]
async fn empty_configured_token_never_matches() {
    let kv = Arc::new(MemoryKv::default());
    let state = ApiState {
        hub: Arc::new(NullHub),
        auth: Auth::new(kv, String::new()),
    };
    let router = Router::new()
        .route("/api/thing", get(page))
        .route_layer(from_fn_with_state(state.clone(), require_auth))
        .with_state(state);
    let request = Request::get("/api/thing")
        .header("authorization", "Bearer ")
        .body(Body::empty())
        .unwrap();
    let r = router.oneshot(request).await.unwrap();
    assert_eq!(r.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn ui_requests_redirect_to_login_with_next() {
    let app = app();
    let r = get_with(&app, "/ui/", &[]).await;
    assert_eq!(r.status, StatusCode::SEE_OTHER);
    assert_eq!(r.location(), "/login?next=/ui/");
}

#[cfg(feature = "ui")]
#[tokio::test]
async fn full_session_flow() {
    let app = app();

    // Setup from loopback, with no password yet.
    let r = get_with(&app, "/setup", &[]).await;
    assert_eq!(r.status, StatusCode::OK);
    assert!(r.body.contains("<form"));
    assert!(!r.body.contains("<script"));
    let r = send(
        &app,
        loopback(),
        "POST",
        "/setup",
        &[],
        &format!("password={PASSWORD}&confirm={PASSWORD}"),
    )
    .await;
    assert_eq!(r.status, StatusCode::SEE_OTHER);
    assert_eq!(r.location(), "/ui/");
    let set_cookie = r.headers["set-cookie"].to_str().unwrap().to_string();
    for part in ["HttpOnly", "SameSite=Strict", "Path=/", "Max-Age=7776000"] {
        assert!(set_cookie.contains(part), "{set_cookie}");
    }
    let setup_cookie = r.cookie();
    let r = get_with(&app, "/ui/", &[("cookie", &setup_cookie)]).await;
    assert_eq!(r.status, StatusCode::OK);
    assert!(r.body.contains("via_token=false"));

    // A fresh login.
    let r = login(&app, lan(), "wrong-password").await;
    assert_eq!(r.status, StatusCode::UNAUTHORIZED);
    assert!(r.body.contains("Wrong password."));
    let r = login(&app, lan(), PASSWORD).await;
    assert_eq!(r.status, StatusCode::SEE_OTHER);
    assert_eq!(r.location(), "/ui/");
    let cookie = r.cookie();
    let r = get_with(&app, "/ui/", &[("cookie", &cookie)]).await;
    assert_eq!(r.status, StatusCode::OK);

    // Logout ends that session only.
    let r = send(&app, lan(), "POST", "/logout", &[("cookie", &cookie)], "").await;
    assert_eq!(r.status, StatusCode::SEE_OTHER);
    assert_eq!(r.location(), "/login");
    assert!(
        r.headers["set-cookie"]
            .to_str()
            .unwrap()
            .contains("Max-Age=0")
    );
    let r = get_with(&app, "/ui/", &[("cookie", &cookie)]).await;
    assert_eq!(r.status, StatusCode::SEE_OTHER);
    let r = get_with(&app, "/ui/", &[("cookie", &setup_cookie)]).await;
    assert_eq!(r.status, StatusCode::OK);

    // A made-up session id gets nowhere.
    let r = get_with(&app, "/ui/", &[("cookie", "lar_session=abc")]).await;
    assert_eq!(r.status, StatusCode::SEE_OTHER);
}

#[cfg(feature = "ui")]
#[tokio::test]
async fn login_page_escapes_and_checks_next() {
    let app = app();
    set_password_via_api(&app, PASSWORD).await;
    let r = get_with(
        &app,
        "/login?next=%22%3E%3Cscript%3Ealert(1)%3C/script%3E",
        &[],
    )
    .await;
    assert_eq!(r.status, StatusCode::OK);
    assert!(!r.body.contains("<script>alert"));

    // A foreign `next` is ignored after login.
    for evil in ["https%3A%2F%2Fevil.example%2F", "%2F%2Fevil.example"] {
        let r = send(
            &app,
            lan(),
            "POST",
            "/login",
            &[],
            &format!("password={PASSWORD}&next={evil}"),
        )
        .await;
        assert_eq!(r.location(), "/ui/");
    }
    let r = send(
        &app,
        lan(),
        "POST",
        "/login",
        &[],
        &format!("password={PASSWORD}&next=%2Fui%2Fplugins"),
    )
    .await;
    assert_eq!(r.location(), "/ui/plugins");
}

#[cfg(feature = "ui")]
#[tokio::test]
async fn setup_from_non_loopback_is_404() {
    let app = app();
    let r = send(&app, lan(), "GET", "/setup", &[], "").await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
    let r = send(
        &app,
        lan(),
        "POST",
        "/setup",
        &[],
        &format!("password={PASSWORD}&confirm={PASSWORD}"),
    )
    .await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
    assert!(app.kv.snapshot().is_empty());
}

#[cfg(feature = "ui")]
#[tokio::test]
async fn setup_when_a_password_exists_is_404() {
    let app = app();
    set_password_via_api(&app, PASSWORD).await;
    let r = get_with(&app, "/setup", &[]).await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
    let r = send(
        &app,
        loopback(),
        "POST",
        "/setup",
        &[],
        "password=another-password&confirm=another-password",
    )
    .await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
    // The old password still works.
    assert_eq!(
        login(&app, lan(), PASSWORD).await.status,
        StatusCode::SEE_OTHER
    );
}

#[cfg(feature = "ui")]
#[tokio::test]
async fn setup_rejects_short_or_mismatched_passwords() {
    let app = app();
    let r = send(
        &app,
        loopback(),
        "POST",
        "/setup",
        &[],
        "password=short&confirm=short",
    )
    .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    let r = send(
        &app,
        loopback(),
        "POST",
        "/setup",
        &[],
        "password=long-enough-1&confirm=long-enough-2",
    )
    .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    assert!(app.kv.snapshot().is_empty());
}

#[cfg(feature = "ui")]
#[tokio::test]
async fn lockout_after_five_failures_and_success_resets() {
    let app = app();
    set_password_via_api(&app, PASSWORD).await;

    // Four failures, a success, and four more: never locked, because success resets the count.
    for _ in 0..4 {
        assert_eq!(
            login(&app, lan(), "nope-nope-nope").await.status,
            StatusCode::UNAUTHORIZED
        );
    }
    assert_eq!(
        login(&app, lan(), PASSWORD).await.status,
        StatusCode::SEE_OTHER
    );
    for _ in 0..4 {
        assert_eq!(
            login(&app, lan(), "nope-nope-nope").await.status,
            StatusCode::UNAUTHORIZED
        );
    }

    // The fifth in a row locks; even the right password is refused now.
    assert_eq!(
        login(&app, lan(), "nope-nope-nope").await.status,
        StatusCode::UNAUTHORIZED
    );
    let r = login(&app, lan(), PASSWORD).await;
    assert_eq!(r.status, StatusCode::TOO_MANY_REQUESTS);
    assert!(r.headers.contains_key("retry-after"));
    assert!(!r.headers.contains_key("set-cookie"));

    // Another address is unaffected.
    let other: SocketAddr = "192.168.1.77:50000".parse().unwrap();
    assert_eq!(
        login(&app, other, PASSWORD).await.status,
        StatusCode::SEE_OTHER
    );
}

#[tokio::test]
async fn foreign_origin_is_403() {
    let app = app();
    let auth = format!("Bearer {TOKEN}");
    let r = send(
        &app,
        loopback(),
        "POST",
        "/api/thing",
        &[("authorization", &auth), ("origin", "http://evil.example")],
        "",
    )
    .await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);

    let r = send(
        &app,
        loopback(),
        "POST",
        "/api/thing",
        &[("authorization", &auth), ("origin", "null")],
        "",
    )
    .await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);

    // The same host passes, and so does a request with no Origin; GET is never checked.
    for origin in [Some("http://lar.local:8123"), None] {
        let mut headers = vec![("authorization", auth.as_str())];
        headers.extend(origin.map(|o| ("origin", o)));
        let r = send(&app, loopback(), "POST", "/api/thing", &headers, "").await;
        assert_eq!(r.status, StatusCode::OK);
    }
    let r = get_with(
        &app,
        "/api/thing",
        &[("authorization", &auth), ("origin", "http://evil.example")],
    )
    .await;
    assert_eq!(r.status, StatusCode::OK);
}

#[cfg(feature = "ui")]
#[tokio::test]
async fn foreign_origin_cannot_log_in() {
    let app = app();
    set_password_via_api(&app, PASSWORD).await;
    let r = send(
        &app,
        lan(),
        "POST",
        "/login",
        &[("origin", "http://evil.example")],
        &format!("password={PASSWORD}"),
    )
    .await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);
}

#[cfg(feature = "ui")]
#[tokio::test]
async fn csrf_mismatch_is_403_and_token_requests_pass() {
    let app = app();
    set_password_via_api(&app, PASSWORD).await;
    let cookie = login(&app, lan(), PASSWORD).await.cookie();
    let page_body = get_with(&app, "/ui/", &[("cookie", &cookie)]).await.body;
    let csrf = page_body
        .strip_prefix("csrf=")
        .and_then(|s| s.split(' ').next())
        .unwrap()
        .to_string();
    assert_eq!(csrf.len(), 32);

    let post = |body: String, headers: Vec<(&'static str, String)>| {
        let app = &app;
        async move {
            let h: Vec<(&str, &str)> = headers.iter().map(|(k, v)| (*k, v.as_str())).collect();
            send(app, lan(), "POST", "/ui/act", &h, &body).await.status
        }
    };
    let c = vec![("cookie", cookie.clone())];
    assert_eq!(
        post("csrf=wrong".into(), c.clone()).await,
        StatusCode::FORBIDDEN
    );
    assert_eq!(post(String::new(), c.clone()).await, StatusCode::FORBIDDEN);
    assert_eq!(post(format!("csrf={csrf}"), c).await, StatusCode::OK);
    // The API token needs no CSRF value.
    let t = vec![("authorization", format!("Bearer {TOKEN}"))];
    assert_eq!(post("x=1".into(), t).await, StatusCode::OK);
}

#[test]
fn check_csrf_unit() {
    let session = Session {
        csrf: "abc".into(),
        via_token: false,
    };
    assert_eq!(check_csrf(&session, "abc"), Ok(()));
    assert_eq!(check_csrf(&session, "abd"), Err(StatusCode::FORBIDDEN));
    assert_eq!(check_csrf(&session, ""), Err(StatusCode::FORBIDDEN));
    let token = Session {
        csrf: String::new(),
        via_token: true,
    };
    assert_eq!(check_csrf(&token, ""), Ok(()));
    // A cookie session with an empty CSRF value must not accept an empty form value.
    let broken = Session {
        csrf: String::new(),
        via_token: false,
    };
    assert_eq!(check_csrf(&broken, ""), Err(StatusCode::FORBIDDEN));
}

#[tokio::test]
async fn password_route_needs_the_token_and_eight_characters() {
    let app = app();
    let post = |headers: Vec<(&'static str, String)>, body: &'static str| {
        let app = &app;
        async move {
            let h: Vec<(&str, &str)> = headers.iter().map(|(k, v)| (*k, v.as_str())).collect();
            send(app, loopback(), "POST", "/api/lar/password", &h, body).await
        }
    };
    let auth = vec![("authorization", format!("Bearer {TOKEN}"))];
    assert_eq!(
        post(vec![], r#"{"password":"long-enough"}"#).await.status,
        StatusCode::UNAUTHORIZED
    );
    let bad = vec![("authorization", "Bearer nope".to_string())];
    assert_eq!(
        post(bad, r#"{"password":"long-enough"}"#).await.status,
        StatusCode::UNAUTHORIZED
    );
    let r = post(auth.clone(), r#"{"password":"short"}"#).await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    assert!(r.body.contains("message"));
    assert_eq!(
        post(auth.clone(), "not json").await.status,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        post(auth.clone(), r#"{"nope":1}"#).await.status,
        StatusCode::BAD_REQUEST
    );
    assert!(app.kv.snapshot().is_empty());
    assert_eq!(
        post(auth, r#"{"password":"exactly8"}"#).await.status,
        StatusCode::NO_CONTENT
    );
    assert_eq!(app.kv.snapshot().len(), 1);
}

#[cfg(feature = "ui")]
#[tokio::test]
async fn changing_the_password_ends_old_sessions() {
    let app = app();
    set_password_via_api(&app, PASSWORD).await;
    let cookie = login(&app, lan(), PASSWORD).await.cookie();
    assert_eq!(
        get_with(&app, "/ui/", &[("cookie", &cookie)]).await.status,
        StatusCode::OK
    );
    set_password_via_api(&app, "a-brand-new-password").await;
    assert_eq!(
        get_with(&app, "/ui/", &[("cookie", &cookie)]).await.status,
        StatusCode::SEE_OTHER
    );
    assert_eq!(
        login(&app, lan(), PASSWORD).await.status,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        login(&app, lan(), "a-brand-new-password").await.status,
        StatusCode::SEE_OTHER
    );
}

/// Collects the fields of every tracing event, to prove secrets stay out of the logs.
struct Capture(Arc<Mutex<String>>);

/// Every event any test in this binary logged. One global subscriber, because `tracing` caches
/// each callsite's interest from the first dispatcher that sees it: with a per-thread subscriber,
/// a test running in parallel without one could cache "never" first and hide this test's events
/// (seen on Linux CI, 2026-11-09).
fn global_log() -> Arc<Mutex<String>> {
    static LOG: std::sync::OnceLock<Arc<Mutex<String>>> = std::sync::OnceLock::new();
    LOG.get_or_init(|| {
        let log = Arc::new(Mutex::new(String::new()));
        // Err would mean another subscriber is installed; nothing else in this binary does that.
        let _ = tracing::subscriber::set_global_default(Capture(log.clone()));
        log
    })
    .clone()
}

struct Fields<'a>(&'a mut String);

impl tracing::field::Visit for Fields<'_> {
    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
        let _ = write!(self.0, "{}={value:?} ", field.name());
    }
}

impl tracing::Subscriber for Capture {
    fn enabled(&self, _: &tracing::Metadata<'_>) -> bool {
        true
    }
    fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }
    fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}
    fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
    fn event(&self, event: &tracing::Event<'_>) {
        let mut text = self.0.lock().unwrap();
        event.record(&mut Fields(&mut text));
        text.push('\n');
    }
    fn enter(&self, _: &tracing::span::Id) {}
    fn exit(&self, _: &tracing::span::Id) {}
}

#[tokio::test]
async fn stored_hash_format_and_no_secret_in_logs_or_debug() {
    // Other tests' events land in the same log; the checks below only look for this test's
    // secret (which no other test uses) and for a lockout line this test causes.
    let log = global_log();
    let app = app();
    let secret = "S3cret-Passw0rd-xyz";
    set_password_via_api(&app, secret).await;

    let snapshot = app.kv.snapshot();
    let stored = String::from_utf8(snapshot["lar/ui_password"].clone()).unwrap();
    let parts: Vec<&str> = stored.split('$').collect();
    assert_eq!(parts.len(), 4, "{stored}");
    assert_eq!(parts[0], "pbkdf2-sha256");
    assert_eq!(parts[1], "600000");
    assert_eq!(parts[2].len(), 32, "16-byte salt as hex");
    assert_eq!(parts[3].len(), 64, "32-byte hash as hex");
    assert!(
        parts[2..]
            .iter()
            .all(|p| p.bytes().all(|b| b.is_ascii_hexdigit()))
    );
    assert!(!stored.contains(secret));
    for value in snapshot.values() {
        assert!(!String::from_utf8_lossy(value).contains(secret));
    }

    // Wrong and right logins, plus a lockout, all produce log lines.
    #[cfg(feature = "ui")]
    {
        for _ in 0..5 {
            login(&app, lan(), "wrong-wrong-wrong").await;
        }
        login(&app, lan(), secret).await;
    }
    let logged = log.lock().unwrap().clone();
    assert!(!logged.contains(secret), "{logged}");
    assert!(!logged.contains(TOKEN), "{logged}");
    #[cfg(feature = "ui")]
    {
        assert!(logged.contains("too many failed logins"), "{logged}");
        assert!(!logged.contains("wrong-wrong-wrong"), "{logged}");
    }

    assert!(!format!("{:?}", app.auth).contains(TOKEN));
}

#[test]
fn generated_tokens_are_64_hex_chars_and_differ() {
    let a = Auth::generate_token();
    let b = Auth::generate_token();
    assert_eq!(a.len(), 64);
    assert!(a.bytes().all(|c| c.is_ascii_hexdigit()));
    assert_ne!(a, b);
}

/// PBKDF2 at 600 000 rounds takes a noticeable time; a login must not freeze the
/// single-threaded runtime while it runs.
#[cfg(feature = "ui")]
#[tokio::test]
async fn hashing_runs_off_the_runtime_thread() {
    let app = app();
    set_password_via_api(&app, PASSWORD).await;

    let ticks = Arc::new(std::sync::atomic::AtomicU32::new(0));
    let counter = ticks.clone();
    let ticker = tokio::spawn(async move {
        loop {
            tokio::time::sleep(std::time::Duration::from_millis(1)).await;
            counter.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
    });
    let started = std::time::Instant::now();
    let r = login(&app, lan(), PASSWORD).await;
    let elapsed = started.elapsed();
    ticker.abort();
    assert_eq!(r.status, StatusCode::SEE_OTHER);

    // If the hash had run on this thread the timer could not have fired during it. Allow for a
    // fast machine by expecting ticks only in proportion to how long the login took.
    let ticked = ticks.load(std::sync::atomic::Ordering::Relaxed);
    let expected = u32::try_from(elapsed.as_millis() / 4).unwrap_or(u32::MAX);
    assert!(
        ticked >= expected.max(1),
        "timer ticked {ticked} times in {elapsed:?}; the runtime was blocked"
    );
}
