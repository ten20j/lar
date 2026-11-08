//! Logins, sessions, CSRF and the API token (D7).
//!
//! Two ways in: `Authorization: Bearer <api token>` (the CLI) and a `lar_session` cookie (the
//! browser UI). The UI password lives in kv as a PBKDF2 hash. Without the `ui` feature there are
//! no login pages and the API is token-only. Docs relied on: ring 0.17 `pbkdf2`, `rand` and
//! `constant_time` modules (docs.rs/ring/0.17).

use std::collections::HashMap;
use std::num::NonZeroU32;
use std::sync::{Arc, Mutex, PoisonError};

use axum::Router;
use axum::body::Bytes;
use axum::extract::{Request, State};
use axum::http::header::{AUTHORIZATION, COOKIE, HOST, ORIGIN};
use axum::http::{HeaderMap, Method, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Redirect, Response};
use axum::routing::post;
use lar_core::Kv;
use ring::rand::{SecureRandom, SystemRandom};
use ring::{hmac, pbkdf2};
use tokio::time::Instant;

use crate::ApiState;

/// Where the password hash is stored.
const PASSWORD_KEY: &str = "lar/ui_password";
/// The hash's work factor (OWASP's 2023 figure for PBKDF2-HMAC-SHA256).
const ITERATIONS: NonZeroU32 = match NonZeroU32::new(600_000) {
    Some(n) => n,
    None => panic!("iteration count is nonzero"),
};
/// The session cookie's name.
const SESSION_COOKIE: &str = "lar_session";
/// How long a session lives (30 days).
#[cfg(feature = "ui")]
const SESSION_TTL: std::time::Duration = std::time::Duration::from_secs(30 * 24 * 3600);
/// The shortest password accepted.
const MIN_PASSWORD_CHARS: usize = 8;

struct SessionEntry {
    csrf: String,
    expires: Instant,
}

/// Password hash, session table, login throttle and the API token.
pub struct Auth {
    kv: Arc<dyn Kv>,
    api_token: String,
    sessions: Mutex<HashMap<String, SessionEntry>>,
    /// Set while the first password is being hashed, so two setups can't race.
    #[cfg(feature = "ui")]
    setup_claimed: std::sync::atomic::AtomicBool,
    /// Consecutive login failures by peer address.
    #[cfg(feature = "ui")]
    failures: Mutex<HashMap<std::net::IpAddr, pages::Failures>>,
}

impl std::fmt::Debug for Auth {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // The token and the sessions are secrets.
        f.debug_struct("Auth").finish_non_exhaustive()
    }
}

impl Auth {
    /// `kv` holds the password hash (`lar/ui_password`); `api_token` is what the CLI sends.
    pub fn new(kv: Arc<dyn Kv>, api_token: String) -> Arc<Self> {
        Arc::new(Self {
            kv,
            api_token,
            sessions: Mutex::new(HashMap::new()),
            #[cfg(feature = "ui")]
            setup_claimed: std::sync::atomic::AtomicBool::new(false),
            #[cfg(feature = "ui")]
            failures: Mutex::new(HashMap::new()),
        })
    }

    /// 32 random bytes as hex.
    pub fn generate_token() -> String {
        // The OS random source failing at startup is unrecoverable, and the signature has no error.
        random_hex(32).expect("the system random number generator failed")
    }

    /// The stored password hash, if a password has been set.
    #[cfg(feature = "ui")]
    async fn stored_password(&self) -> Result<Option<String>, lar_core::KvError> {
        let bytes = self.kv.get(PASSWORD_KEY).await?;
        Ok(bytes.and_then(|b| String::from_utf8(b).ok()))
    }

    /// Hashes and stores a new password. Existing sessions end, since the old password may be
    /// the reason for the change.
    async fn store_password(&self, password: &str) -> Result<(), ()> {
        let hash = hash_password(password.to_owned()).await.ok_or(())?;
        self.kv.put(PASSWORD_KEY, hash.into_bytes());
        self.sessions
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
        Ok(())
    }

    fn token_matches(&self, headers: &HeaderMap) -> bool {
        let Some(value) = headers.get(AUTHORIZATION).and_then(|v| v.to_str().ok()) else {
            return false;
        };
        let Some((scheme, token)) = value.split_once(' ') else {
            return false;
        };
        scheme.eq_ignore_ascii_case("bearer")
            && !self.api_token.is_empty()
            && ct_eq(token.trim().as_bytes(), self.api_token.as_bytes())
    }

    fn session_for_cookie(&self, headers: &HeaderMap) -> Option<Session> {
        let id = cookie_value(headers, SESSION_COOKIE)?;
        let mut sessions = self.sessions.lock().unwrap_or_else(PoisonError::into_inner);
        match sessions.get(id) {
            Some(entry) if entry.expires > Instant::now() => Some(Session {
                csrf: entry.csrf.clone(),
                via_token: false,
            }),
            Some(_) => {
                sessions.remove(id);
                None
            }
            None => None,
        }
    }

    fn authenticate(&self, headers: &HeaderMap) -> Option<Session> {
        if self.token_matches(headers) {
            return Some(Session {
                csrf: String::new(),
                via_token: true,
            });
        }
        self.session_for_cookie(headers)
    }

    /// Starts a session; returns its cookie id.
    #[cfg(feature = "ui")]
    fn create_session(&self) -> Option<String> {
        let id = random_hex(32)?;
        let csrf = random_hex(16)?;
        let now = Instant::now();
        let mut sessions = self.sessions.lock().unwrap_or_else(PoisonError::into_inner);
        sessions.retain(|_, s| s.expires > now);
        sessions.insert(
            id.clone(),
            SessionEntry {
                csrf,
                expires: now + SESSION_TTL,
            },
        );
        Some(id)
    }

    #[cfg(feature = "ui")]
    fn end_session(&self, headers: &HeaderMap) {
        if let Some(id) = cookie_value(headers, SESSION_COOKIE) {
            self.sessions
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .remove(id);
        }
    }
}

/// Inserted into request extensions by the auth middleware.
#[derive(Clone)]
pub struct Session {
    /// The value forms must echo back (token requests need none).
    pub csrf: String,
    /// True when the request authenticated with the API token rather than a login cookie.
    pub via_token: bool,
}

/// The auth middleware: lets authenticated requests through with a [`Session`] extension,
/// answers `401` to API requests and redirects page requests to `/login`.
/// Wired with `axum::middleware::from_fn_with_state`.
pub async fn require_auth(
    State(state): State<ApiState>,
    mut request: Request,
    next: Next,
) -> Response {
    if origin_mismatch(request.method(), request.headers()) {
        return forbidden();
    }
    match state.auth.authenticate(request.headers()) {
        Some(session) => {
            request.extensions_mut().insert(session);
            next.run(request).await
        }
        None => {
            let uri = request.uri();
            if uri.path().starts_with("/ui") {
                let target = uri.path_and_query().map_or(uri.path(), |p| p.as_str());
                Redirect::to(&format!("/login?next={}", percent_encode(target))).into_response()
            } else {
                message(StatusCode::UNAUTHORIZED, "Unauthorized")
            }
        }
    }
}

/// Checks a form's CSRF value against the session; token requests always pass.
pub fn check_csrf(session: &Session, form_value: &str) -> Result<(), StatusCode> {
    if session.via_token {
        return Ok(());
    }
    if !session.csrf.is_empty() && ct_eq(form_value.as_bytes(), session.csrf.as_bytes()) {
        Ok(())
    } else {
        Err(StatusCode::FORBIDDEN)
    }
}

/// Constant-time equality. ring 0.17 deprecates `constant_time::verify_slices_are_equal`, so
/// both sides go through HMAC-SHA256 under a fixed key and `hmac::verify` (which compares in
/// constant time) checks the tags; this also hides the length.
fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    let key = hmac::Key::new(hmac::HMAC_SHA256, b"lar-auth-compare");
    let tag = hmac::sign(&key, a);
    hmac::verify(&key, b, tag.as_ref()).is_ok()
}

/// /login, /logout, /setup, and `POST /api/lar/password`. These routes are not behind
/// [`require_auth`]; the password route checks the API token itself.
pub fn routes() -> Router<ApiState> {
    let router = Router::new().route("/api/lar/password", post(change_password));
    #[cfg(feature = "ui")]
    let router = router.merge(pages::routes());
    router
}

/// `POST /api/lar/password` with `{"password": "..."}`; API token only.
async fn change_password(
    State(state): State<ApiState>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if !state.auth.token_matches(&headers) {
        return message(StatusCode::UNAUTHORIZED, "Unauthorized");
    }
    let password = serde_json::from_slice::<serde_json::Value>(&body)
        .ok()
        .and_then(|v| {
            v.get("password")
                .and_then(|p| p.as_str().map(str::to_owned))
        });
    let Some(password) = password else {
        return message(StatusCode::BAD_REQUEST, "Expected {\"password\": \"...\"}.");
    };
    if password.chars().count() < MIN_PASSWORD_CHARS {
        return message(
            StatusCode::BAD_REQUEST,
            "The password needs at least 8 characters.",
        );
    }
    match state.auth.store_password(&password).await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(()) => message(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Could not hash the password.",
        ),
    }
}

fn message(status: StatusCode, text: &str) -> Response {
    (status, axum::Json(serde_json::json!({ "message": text }))).into_response()
}

fn forbidden() -> Response {
    message(StatusCode::FORBIDDEN, "Forbidden")
}

/// True for an unsafe request whose `Origin` names a different host than `Host`.
/// Requests without an `Origin` (curl, the CLI) pass: they can't be forged by a browser.
fn origin_mismatch(method: &Method, headers: &HeaderMap) -> bool {
    if matches!(*method, Method::GET | Method::HEAD | Method::OPTIONS) {
        return false;
    }
    let Some(origin) = headers.get(ORIGIN) else {
        return false;
    };
    let host = headers
        .get(HOST)
        .and_then(|h| h.to_str().ok())
        .unwrap_or_default();
    let origin_host = origin
        .to_str()
        .ok()
        .and_then(|o| o.split_once("://"))
        .map(|(_, rest)| rest.split('/').next().unwrap_or_default())
        .unwrap_or_default();
    host.is_empty() || !origin_host.eq_ignore_ascii_case(host)
}

fn cookie_value<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers
        .get_all(COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .find_map(|pair| {
            let (k, v) = pair.trim().split_once('=')?;
            (k == name).then_some(v)
        })
}

/// Percent-encodes everything but unreserved characters and `/`, for a `next=` value.
fn percent_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~' | b'/') {
            out.push(char::from(b));
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(feature = "ui")]
fn unhex(s: &str) -> Option<Vec<u8>> {
    if !s.len().is_multiple_of(2) {
        return None;
    }
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(s.get(i..i + 2)?, 16).ok())
        .collect()
}

fn random_hex(len: usize) -> Option<String> {
    let mut buf = vec![0u8; len];
    SystemRandom::new().fill(&mut buf).ok()?;
    Some(hex(&buf))
}

/// `pbkdf2-sha256$600000$<hex salt>$<hex hash>`, computed off the async runtime.
async fn hash_password(password: String) -> Option<String> {
    tokio::task::spawn_blocking(move || {
        let mut salt = [0u8; 16];
        SystemRandom::new().fill(&mut salt).ok()?;
        let mut out = [0u8; 32];
        pbkdf2::derive(
            pbkdf2::PBKDF2_HMAC_SHA256,
            ITERATIONS,
            &salt,
            password.as_bytes(),
            &mut out,
        );
        Some(format!(
            "pbkdf2-sha256${}${}${}",
            ITERATIONS.get(),
            hex(&salt),
            hex(&out)
        ))
    })
    .await
    .ok()
    .flatten()
}

/// Checks a password against a stored hash, off the async runtime. A malformed hash never matches.
#[cfg(feature = "ui")]
async fn verify_password(stored: String, password: String) -> bool {
    tokio::task::spawn_blocking(move || verify_blocking(&stored, &password).is_some())
        .await
        .unwrap_or(false)
}

#[cfg(feature = "ui")]
fn verify_blocking(stored: &str, password: &str) -> Option<()> {
    let mut parts = stored.split('$');
    if parts.next()? != "pbkdf2-sha256" {
        return None;
    }
    let iterations = NonZeroU32::new(parts.next()?.parse().ok()?)?;
    let salt = unhex(parts.next()?)?;
    let hash = unhex(parts.next()?)?;
    if parts.next().is_some() {
        return None;
    }
    pbkdf2::verify(
        pbkdf2::PBKDF2_HMAC_SHA256,
        iterations,
        &salt,
        password.as_bytes(),
        &hash,
    )
    .ok()
}

/// The login, logout and setup pages (feature `ui`).
#[cfg(feature = "ui")]
mod pages {
    use std::collections::HashMap;
    use std::net::{IpAddr, SocketAddr};
    use std::sync::PoisonError;
    use std::sync::atomic::Ordering;

    use axum::Form;
    use axum::Router;
    use axum::extract::{ConnectInfo, Query, State};
    use axum::http::header::{RETRY_AFTER, SET_COOKIE};
    use axum::http::{HeaderMap, StatusCode};
    use axum::response::{Html, IntoResponse, Redirect, Response};
    use axum::routing::{get, post};
    use minijinja::{Environment, context};
    use tokio::time::{Duration, Instant};

    use super::{
        MIN_PASSWORD_CHARS, SESSION_COOKIE, SESSION_TTL, forbidden, message, origin_mismatch,
        verify_password,
    };
    use crate::ApiState;

    /// Failures in a row before the lockout.
    const MAX_FAILURES: u32 = 5;
    /// How long `/login` refuses after that.
    const LOCKOUT: Duration = Duration::from_secs(30);

    const LOGIN_HTML: &str = include_str!("../templates/login.html");
    const SETUP_HTML: &str = include_str!("../templates/setup.html");

    /// One peer's run of failed logins.
    #[derive(Default)]
    pub(super) struct Failures {
        count: u32,
        locked_until: Option<Instant>,
    }

    pub(super) fn routes() -> Router<ApiState> {
        Router::new()
            .route("/login", get(login_page).post(login_submit))
            .route("/logout", post(logout))
            .route("/setup", get(setup_page).post(setup_submit))
    }

    fn render(
        name: &'static str,
        source: &'static str,
        status: StatusCode,
        ctx: minijinja::Value,
    ) -> Response {
        let mut env = Environment::new();
        // `.html` template names turn auto-escaping on.
        let rendered = env
            .add_template(name, source)
            .and_then(|()| env.get_template(name))
            .and_then(|t| t.render(ctx));
        match rendered {
            Ok(body) => (status, Html(body)).into_response(),
            Err(e) => {
                tracing::error!(error = %e, "cannot render a page");
                message(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "Could not render the page.",
                )
            }
        }
    }

    fn login_view(next: &str, error: Option<&str>, status: StatusCode) -> Response {
        render("login.html", LOGIN_HTML, status, context! { next, error })
    }

    fn setup_view(error: Option<&str>, status: StatusCode) -> Response {
        render("setup.html", SETUP_HTML, status, context! { error })
    }

    /// Only same-site paths: anything else (`//evil`, `http://…`) falls back to the UI home.
    fn safe_next(next: Option<&str>) -> String {
        match next {
            Some(n)
                if n.starts_with('/')
                    && !n.starts_with("//")
                    && !n.contains('\\')
                    && !n.chars().any(char::is_control) =>
            {
                n.to_owned()
            }
            _ => "/ui/".to_owned(),
        }
    }

    fn session_cookie(id: &str) -> String {
        format!(
            "{SESSION_COOKIE}={id}; HttpOnly; SameSite=Strict; Path=/; Max-Age={}",
            SESSION_TTL.as_secs()
        )
    }

    fn clear_cookie() -> String {
        format!("{SESSION_COOKIE}=; HttpOnly; SameSite=Strict; Path=/; Max-Age=0")
    }

    fn server_error() -> Response {
        message(StatusCode::INTERNAL_SERVER_ERROR, "Internal error.")
    }

    async fn login_page(
        State(state): State<ApiState>,
        ConnectInfo(peer): ConnectInfo<SocketAddr>,
        Query(query): Query<HashMap<String, String>>,
    ) -> Response {
        if matches!(state.auth.stored_password().await, Ok(None)) && peer.ip().is_loopback() {
            return Redirect::to("/setup").into_response();
        }
        login_view(
            &safe_next(query.get("next").map(String::as_str)),
            None,
            StatusCode::OK,
        )
    }

    fn locked_until(state: &ApiState, ip: IpAddr) -> Option<Duration> {
        let failures = state
            .auth
            .failures
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let until = failures.get(&ip)?.locked_until?;
        until.checked_duration_since(Instant::now())
    }

    fn record_failure(state: &ApiState, ip: IpAddr) {
        let now = Instant::now();
        let mut failures = state
            .auth
            .failures
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        // Keep the table small even if somebody sprays from many addresses.
        if failures.len() > 1024 {
            failures.retain(|_, f| f.locked_until.is_some_and(|t| t > now));
        }
        let entry = failures.entry(ip).or_default();
        entry.count += 1;
        if entry.count >= MAX_FAILURES {
            entry.count = 0;
            entry.locked_until = Some(now + LOCKOUT);
            tracing::warn!(%ip, "too many failed logins; locking the login for 30 s");
        }
    }

    async fn login_submit(
        State(state): State<ApiState>,
        ConnectInfo(peer): ConnectInfo<SocketAddr>,
        request_headers: HeaderMap,
        Form(form): Form<HashMap<String, String>>,
    ) -> Response {
        if origin_mismatch(&axum::http::Method::POST, &request_headers) {
            return forbidden();
        }
        let next = safe_next(form.get("next").map(String::as_str));
        if let Some(wait) = locked_until(&state, peer.ip()) {
            let mut response = login_view(
                &next,
                Some("Too many failed attempts. Try again in a little while."),
                StatusCode::TOO_MANY_REQUESTS,
            );
            if let Ok(v) = wait.as_secs().max(1).to_string().parse() {
                response.headers_mut().insert(RETRY_AFTER, v);
            }
            return response;
        }
        let Ok(stored) = state.auth.stored_password().await else {
            return server_error();
        };
        let password = form.get("password").cloned().unwrap_or_default();
        let ok = match stored {
            Some(stored) => verify_password(stored, password).await,
            None => false,
        };
        if !ok {
            record_failure(&state, peer.ip());
            return login_view(&next, Some("Wrong password."), StatusCode::UNAUTHORIZED);
        }
        state
            .auth
            .failures
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&peer.ip());
        let Some(id) = state.auth.create_session() else {
            return server_error();
        };
        tracing::info!(peer = %peer.ip(), "UI login");
        ([(SET_COOKIE, session_cookie(&id))], Redirect::to(&next)).into_response()
    }

    async fn logout(State(state): State<ApiState>, headers: HeaderMap) -> Response {
        // SameSite=Strict plus the Origin check cover forged logouts; no CSRF field is required.
        if origin_mismatch(&axum::http::Method::POST, &headers) {
            return forbidden();
        }
        state.auth.end_session(&headers);
        ([(SET_COOKIE, clear_cookie())], Redirect::to("/login")).into_response()
    }

    /// Setup is only for the first password, and only from the machine itself.
    async fn setup_allowed(state: &ApiState, peer: SocketAddr) -> bool {
        peer.ip().is_loopback() && matches!(state.auth.stored_password().await, Ok(None))
    }

    async fn setup_page(
        State(state): State<ApiState>,
        ConnectInfo(peer): ConnectInfo<SocketAddr>,
    ) -> Response {
        if !setup_allowed(&state, peer).await {
            return crate::states::not_found().await;
        }
        setup_view(None, StatusCode::OK)
    }

    async fn setup_submit(
        State(state): State<ApiState>,
        ConnectInfo(peer): ConnectInfo<SocketAddr>,
        headers: HeaderMap,
        Form(form): Form<HashMap<String, String>>,
    ) -> Response {
        if origin_mismatch(&axum::http::Method::POST, &headers) {
            return forbidden();
        }
        if !setup_allowed(&state, peer).await {
            return crate::states::not_found().await;
        }
        let password = form.get("password").map(String::as_str).unwrap_or_default();
        if password.chars().count() < MIN_PASSWORD_CHARS {
            return setup_view(
                Some("The password needs at least 8 characters."),
                StatusCode::BAD_REQUEST,
            );
        }
        if form.get("confirm").map(String::as_str) != Some(password) {
            return setup_view(Some("The two passwords differ."), StatusCode::BAD_REQUEST);
        }
        // Claim setup so a second request can't also pass the check while this one hashes.
        if state.auth.setup_claimed.swap(true, Ordering::AcqRel) {
            return crate::states::not_found().await;
        }
        if state.auth.store_password(password).await.is_err() {
            state.auth.setup_claimed.store(false, Ordering::Release);
            return server_error();
        }
        let Some(id) = state.auth.create_session() else {
            return server_error();
        };
        tracing::info!("UI password set");
        ([(SET_COOKIE, session_cookie(&id))], Redirect::to("/ui/")).into_response()
    }
}
