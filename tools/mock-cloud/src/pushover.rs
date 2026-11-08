//! The Pushover mock: `POST /1/messages.json`, modelled on <https://pushover.net/api>.
//!
//! It records every accepted message (the form fields, as sent), checks `token` and `user`
//! against configured values and enforces the documented limits. Test hooks inject 5xx failures
//! and the monthly-quota `429`.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use axum::extract::{Form, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use axum::{Json, Router};
use serde_json::{Value, json};

/// Pushover's documented limits.
const MAX_MESSAGE_CHARS: usize = 1024;
const MAX_TITLE_CHARS: usize = 250;
const MIN_RETRY: u32 = 30;
const MAX_EXPIRE: u32 = 10_800;

#[derive(Default)]
struct Inner {
    /// Accepted credentials; `None` accepts anything non-empty.
    credentials: Option<(String, String)>,
    messages: Vec<HashMap<String, String>>,
    /// Every request that reached the endpoint, accepted or not.
    attempts: usize,
    fail_remaining: u32,
    fail_status: u16,
    quota_exceeded: bool,
}

/// Test hooks for the Pushover mock.
#[derive(Clone, Default)]
pub struct Handle(Arc<Mutex<Inner>>);

impl Handle {
    fn lock(&self) -> MutexGuard<'_, Inner> {
        // A panicking test thread must not hide what was recorded.
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Only this `token` and `user` pair is accepted; anything else gets a 400.
    pub fn set_credentials(&self, token: &str, user: &str) {
        self.lock().credentials = Some((token.to_string(), user.to_string()));
    }

    /// The form fields of every accepted message, oldest first.
    pub fn messages(&self) -> Vec<HashMap<String, String>> {
        self.lock().messages.clone()
    }

    /// How many requests reached the endpoint, including failed and rejected ones.
    pub fn attempts(&self) -> usize {
        self.lock().attempts
    }

    /// Answers the next `n` requests with `status` (say 500) and does not record them.
    pub fn fail_next(&self, n: u32, status: u16) {
        let mut inner = self.lock();
        inner.fail_remaining = n;
        inner.fail_status = status;
    }

    /// While set, every request gets the `429` monthly-limit error.
    pub fn set_quota_exceeded(&self, on: bool) {
        self.lock().quota_exceeded = on;
    }
}

/// The mock's routes, served under `/pushover`.
pub fn router(h: Handle) -> Router {
    Router::new()
        .route("/1/messages.json", post(messages))
        .with_state(h)
}

fn rejected(status: StatusCode, errors: Vec<String>) -> Response {
    let body = json!({"status": 0, "request": "mock-request", "errors": errors});
    (status, Json(body)).into_response()
}

fn chars(fields: &HashMap<String, String>, key: &str) -> usize {
    fields.get(key).map_or(0, |v| v.chars().count())
}

fn number(fields: &HashMap<String, String>, key: &str) -> Option<i64> {
    fields.get(key).and_then(|v| v.parse().ok())
}

/// The problems Pushover would report for `fields`, in its wording where we know it.
fn validate(fields: &HashMap<String, String>) -> Vec<String> {
    let mut errors = Vec::new();
    if fields.get("message").is_none_or(String::is_empty) {
        errors.push("message cannot be blank".to_string());
    }
    if chars(fields, "message") > MAX_MESSAGE_CHARS {
        errors.push(format!(
            "message is too long (maximum is {MAX_MESSAGE_CHARS} characters)"
        ));
    }
    if chars(fields, "title") > MAX_TITLE_CHARS {
        errors.push(format!(
            "title is too long (maximum is {MAX_TITLE_CHARS} characters)"
        ));
    }
    if let Some(p) = fields.get("priority") {
        match p.parse::<i64>() {
            Ok(-2..=2) => {}
            _ => errors.push("priority is invalid".to_string()),
        }
    }
    if number(fields, "priority") == Some(2) {
        match number(fields, "retry") {
            Some(r) if r >= i64::from(MIN_RETRY) => {}
            _ => errors.push(format!(
                "retry must be supplied with priority=2 and be at least {MIN_RETRY}"
            )),
        }
        match number(fields, "expire") {
            Some(e) if (1..=i64::from(MAX_EXPIRE)).contains(&e) => {}
            _ => errors.push(format!(
                "expire must be supplied with priority=2 and be at most {MAX_EXPIRE}"
            )),
        }
    }
    errors
}

async fn messages(
    State(h): State<Handle>,
    Form(fields): Form<HashMap<String, String>>,
) -> Response {
    let mut inner = h.lock();
    inner.attempts += 1;
    if inner.fail_remaining > 0 {
        inner.fail_remaining -= 1;
        let status =
            StatusCode::from_u16(inner.fail_status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
        return (status, "upstream trouble").into_response();
    }
    if inner.quota_exceeded {
        return rejected(
            StatusCode::TOO_MANY_REQUESTS,
            vec!["monthly message limit reached".into()],
        );
    }
    let token = fields.get("token").map(String::as_str).unwrap_or_default();
    let user = fields.get("user").map(String::as_str).unwrap_or_default();
    let ok = match &inner.credentials {
        Some((t, u)) => token == t && user == u,
        None => !token.is_empty() && !user.is_empty(),
    };
    if !ok {
        let body = json!({
            "status": 0,
            "request": "mock-request",
            "token": "invalid",
            "errors": ["application token is invalid, see https://pushover.net/api"],
        });
        return (StatusCode::BAD_REQUEST, Json(body)).into_response();
    }
    let errors = validate(&fields);
    if !errors.is_empty() {
        return rejected(StatusCode::BAD_REQUEST, errors);
    }
    let emergency = number(&fields, "priority") == Some(2);
    inner.messages.push(fields);
    let n = inner.messages.len();
    let mut body: Value = json!({"status": 1, "request": format!("mock-request-{n}")});
    if emergency && let Some(obj) = body.as_object_mut() {
        obj.insert("receipt".into(), format!("mock-receipt-{n}").into());
    }
    Json(body).into_response()
}
