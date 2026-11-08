//! Logins, sessions, CSRF and the API token (D7). Stub: card U1 fills this in.

use std::sync::Arc;

use axum::Router;
use axum::extract::{Request, State};
use axum::http::StatusCode;
use axum::middleware::Next;
use axum::response::Response;
use lar_core::Kv;

use crate::ApiState;

/// Password hash, session table, login throttle and the API token.
pub struct Auth {}

impl Auth {
    /// `kv` holds the password hash (`lar/ui_password`); `api_token` is what the CLI sends.
    pub fn new(_kv: Arc<dyn Kv>, _api_token: String) -> Arc<Self> {
        todo!("card U1")
    }

    /// 32 random bytes as hex.
    pub fn generate_token() -> String {
        todo!("card U1")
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
    State(_state): State<ApiState>,
    _request: Request,
    _next: Next,
) -> Response {
    todo!("card U1")
}

/// Checks a form's CSRF value against the session; token requests always pass.
pub fn check_csrf(_session: &Session, _form_value: &str) -> Result<(), StatusCode> {
    todo!("card U1")
}

/// /login, /logout, /setup, and `POST /api/lar/password`. These routes are not behind
/// [`require_auth`]; the password route checks the API token itself.
pub fn routes() -> Router<ApiState> {
    Router::new()
}
