//! The real Deco over HTTP: login, encrypted requests, session handling (Phase 4 plan sections
//! 2.2 and 5.8; D46, D47). Bodies: card SE.

use std::collections::VecDeque;
use std::fmt;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use reqwest::header::{CONTENT_TYPE, COOKIE, SET_COOKIE};
use serde_json::{Value, json};
use tokio::sync::Mutex as AsyncMutex;
use tokio::time::Instant;

use crate::crypto::{AesKeys, Random, RsaKey, md5_hex, quote_plus, sign_text};
use crate::model::{self, Client, DecoUnit, Mac};
use crate::{ApiError, DecoApi};

/// Settings the session needs; `Debug` redacts the password.
#[derive(Clone)]
pub struct SessionConfig {
    /// `http://host`.
    pub base: String,
    /// The Deco's local user name.
    pub username: String,
    /// The owner password.
    pub password: String,
    /// How long one request may take.
    pub timeout: Duration,
}

impl fmt::Debug for SessionConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SessionConfig")
            .field("base", &self.base)
            .field("username", &self.username)
            .field("password", &"<redacted>")
            .field("timeout", &self.timeout)
            .finish()
    }
}

/// D46's login backoff; tests shorten it.
#[derive(Clone, Copy, Debug)]
pub struct LoginLimits {
    /// The period in which logins are counted (10 minutes).
    pub window: Duration,
    /// How many logins fit in the window before waiting starts (3).
    pub max_logins: u32,
    /// The first wait (60 s); it doubles each time.
    pub first_wait: Duration,
    /// The longest wait (15 minutes).
    pub max_wait: Duration,
}

impl Default for LoginLimits {
    fn default() -> Self {
        Self {
            window: Duration::from_secs(600),
            max_logins: 3,
            first_wait: Duration::from_secs(60),
            max_wait: Duration::from_secs(900),
        }
    }
}

/// How long a logout may take (best effort within 2 s).
const LOGOUT_TIMEOUT: Duration = Duration::from_secs(2);

/// A string that must never reach a log; its `Debug` hides it.
struct Secret(String);

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("<redacted>")
    }
}

/// What a logged-in session holds. Its `Debug` shows no value.
#[derive(Debug)]
struct Session {
    stok: Secret,
    cookie: Secret,
    aes: AesKeys,
    signing: RsaKey,
    seq: u64,
}

/// Everything that changes while the session runs; one request at a time holds it.
#[derive(Debug)]
struct State {
    /// The password key; fetched once, and again only after a login fails with a protocol error.
    password_key: Option<RsaKey>,
    session: Option<Session>,
    /// D47: the Deco refused the password, so nothing is sent until the process restarts.
    wrong_password: Option<ApiError>,
    /// When the recent logins were sent (D46).
    recent: VecDeque<Instant>,
    /// No new login before this time.
    blocked_until: Option<Instant>,
    /// The wait the next backoff will use.
    next_wait: Duration,
}

/// Why one exchange with the Deco did not give an answer.
enum Bad {
    /// The session is over (HTTP 401/403, error code -5002, or empty data).
    Expired,
    /// Any other failure.
    Api(ApiError),
}

impl From<ApiError> for Bad {
    fn from(e: ApiError) -> Self {
        Bad::Api(e)
    }
}

/// The real Deco over HTTP.
pub struct HttpDeco {
    http: reqwest::Client,
    cfg: SessionConfig,
    limits: LoginLimits,
    rng: std::sync::Mutex<Box<dyn Random>>,
    state: AsyncMutex<State>,
    logins: AtomicU32,
    has_session: AtomicBool,
}

impl fmt::Debug for HttpDeco {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HttpDeco")
            .field("base", &self.cfg.base)
            .field("session", &self.has_session.load(Ordering::Relaxed))
            .finish()
    }
}

/// Whole seconds, rounded up, so a caller never sees "retry in 0s".
fn secs_up(d: Duration) -> u64 {
    d.as_secs() + u64::from(d.subsec_nanos() > 0)
}

/// A readable reason for a failed HTTP exchange; `without_url` keeps the `stok` out of it.
fn net_error(e: reqwest::Error, timeout: Duration) -> ApiError {
    let e = e.without_url();
    if e.is_timeout() {
        ApiError::Unreachable(format!("timed out after {timeout:?}"))
    } else if e.is_connect() {
        ApiError::Unreachable("could not connect".to_string())
    } else {
        ApiError::Unreachable(e.to_string())
    }
}

/// Reads a hex `[n, e]` pair from `result[field]`.
fn key_pair(result: &Value, field: &str) -> Result<RsaKey, ApiError> {
    let pair = result.get(field).and_then(Value::as_array);
    let (Some(n), Some(e)) = (
        pair.and_then(|p| p.first()).and_then(Value::as_str),
        pair.and_then(|p| p.get(1)).and_then(Value::as_str),
    ) else {
        return Err(ApiError::Protocol(format!("no {field} key in the answer")));
    };
    RsaKey::from_hex(n, e).map_err(|e| ApiError::Protocol(e.to_string()))
}

/// The `result` of an unencrypted login-step answer.
fn plain_result(status: u16, text: &str) -> Result<Value, ApiError> {
    if !(200..300).contains(&status) {
        return Err(ApiError::Unreachable(format!("HTTP {status}")));
    }
    let v: Value = serde_json::from_str(text)
        .map_err(|_| ApiError::Protocol("the answer was not JSON".to_string()))?;
    if v.get("error_code").and_then(Value::as_i64) != Some(0) {
        return Err(ApiError::Protocol(
            "the Deco gave an error code".to_string(),
        ));
    }
    v.get("result")
        .cloned()
        .ok_or_else(|| ApiError::Protocol("no result in the answer".to_string()))
}

/// Turns an HTTP answer into the decrypted JSON object. The caller reads `error_code`.
fn read_answer(status: u16, text: &str, aes: &AesKeys) -> Result<Value, Bad> {
    if status == 401 || status == 403 {
        return Err(Bad::Expired);
    }
    if !(200..300).contains(&status) {
        return Err(ApiError::Unreachable(format!("HTTP {status}")).into());
    }
    let outer: Value = serde_json::from_str(text)
        .map_err(|_| ApiError::Protocol("the answer was not JSON".to_string()))?;
    let Some(data) = outer.get("data") else {
        return Ok(outer);
    };
    let Some(data) = data.as_str() else {
        return Err(ApiError::Protocol("the data field was not text".to_string()).into());
    };
    if data.is_empty() {
        return Err(Bad::Expired);
    }
    let plain = aes
        .decrypt_b64(data)
        .map_err(|_| ApiError::Protocol("the answer could not be decrypted".to_string()))?;
    serde_json::from_slice(&plain)
        .map_err(|_| ApiError::Protocol("the decrypted answer was not JSON".to_string()).into())
}

impl HttpDeco {
    /// A session that has not logged in yet.
    pub fn new(
        http: reqwest::Client,
        cfg: SessionConfig,
        limits: LoginLimits,
        rng: Box<dyn Random>,
    ) -> Self {
        let state = State {
            password_key: None,
            session: None,
            wrong_password: None,
            recent: VecDeque::new(),
            blocked_until: None,
            next_wait: limits.first_wait,
        };
        Self {
            http,
            cfg,
            limits,
            rng: std::sync::Mutex::new(rng),
            state: AsyncMutex::new(state),
            logins: AtomicU32::new(0),
            has_session: AtomicBool::new(false),
        }
    }

    /// How many logins this session has sent (for tests and the status page).
    pub fn logins(&self) -> u32 {
        self.logins.load(Ordering::Relaxed)
    }

    /// The decrypted `result` of any request, as the Deco sent it. Only the live check
    /// (`login_live`) uses it, to record real answers for the parsers' fixtures.
    #[doc(hidden)]
    pub async fn raw_result(&self, route: &str, payload: Value) -> Result<Value, ApiError> {
        self.call(route, payload).await
    }

    /// Posts `body` to `{base}/cgi-bin/luci/;stok={stok}/{route}`; returns the status, the
    /// `Set-Cookie` values and the text.
    async fn post(
        &self,
        stok: &str,
        route: &str,
        body: String,
        cookie: Option<&str>,
        timeout: Duration,
    ) -> Result<(u16, Vec<String>, String), ApiError> {
        // Built by hand so the `;` in `;stok=` stays as it is.
        let url = format!("{}/cgi-bin/luci/;stok={stok}/{route}", self.cfg.base);
        let mut req = self
            .http
            .post(url)
            .header(CONTENT_TYPE, "application/json")
            .timeout(timeout)
            .body(body);
        if let Some(c) = cookie {
            req = req.header(COOKIE, format!("sysauth={c}"));
        }
        let resp = req.send().await.map_err(|e| net_error(e, timeout))?;
        let status = resp.status().as_u16();
        let cookies = resp
            .headers()
            .get_all(SET_COOKIE)
            .iter()
            .filter_map(|v| v.to_str().ok())
            .map(str::to_string)
            .collect();
        let text = resp.text().await.map_err(|e| net_error(e, timeout))?;
        Ok((status, cookies, text))
    }

    /// Builds `sign=…&data=…` for a payload (plan section 2.2).
    fn encode(
        &self,
        aes: &AesKeys,
        signing: &RsaKey,
        seq: u64,
        payload: &Value,
    ) -> Result<String, ApiError> {
        let data = aes.encrypt_b64(payload.to_string().as_bytes());
        let h = md5_hex(format!("{}{}", self.cfg.username, self.cfg.password).as_bytes());
        let text = sign_text(aes, &h, seq, data.len());
        let sign = {
            let mut rng = self
                .rng
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            signing
                .encrypt_hex(text.as_bytes(), &mut **rng)
                .map_err(|e| ApiError::Protocol(e.to_string()))?
        };
        Ok(format!("sign={sign}&data={}", quote_plus(&data)))
    }

    /// D46: may a login go out now? Records nothing.
    fn check_backoff(&self, st: &mut State, now: Instant) -> Result<(), ApiError> {
        while let Some(first) = st.recent.front() {
            if now.duration_since(*first) >= self.limits.window {
                st.recent.pop_front();
            } else {
                break;
            }
        }
        if st.recent.is_empty() {
            // A quiet window: forget the old waits.
            st.next_wait = self.limits.first_wait;
            st.blocked_until = None;
        }
        if let Some(until) = st.blocked_until {
            if now < until {
                return Err(ApiError::LoginBackoff(secs_up(until - now)));
            }
            // The wait is over: one more try is allowed.
            st.blocked_until = None;
            return Ok(());
        }
        if st.recent.len() >= self.limits.max_logins as usize {
            let wait = st.next_wait;
            st.blocked_until = Some(now + wait);
            st.next_wait = (wait * 2).min(self.limits.max_wait);
            tracing::warn!(wait_secs = wait.as_secs(), "too many Deco logins; waiting");
            return Err(ApiError::LoginBackoff(secs_up(wait)));
        }
        Ok(())
    }

    /// Logs in and stores the session.
    async fn login(&self, st: &mut State) -> Result<(), ApiError> {
        let now = Instant::now();
        self.check_backoff(st, now)?;
        st.recent.push_back(now);
        self.logins.fetch_add(1, Ordering::Relaxed);
        let result = self.login_steps(st).await;
        if matches!(result, Err(ApiError::Protocol(_))) {
            // The key may have changed (a firmware update); fetch it again next time.
            st.password_key = None;
        }
        result
    }

    async fn login_steps(&self, st: &mut State) -> Result<(), ApiError> {
        let timeout = self.cfg.timeout;
        let read = json!({"operation": "read"}).to_string();
        if st.password_key.is_none() {
            let (status, _, text) = self
                .post("", "login?form=keys", read.clone(), None, timeout)
                .await?;
            let result = plain_result(status, &text)?;
            st.password_key = Some(key_pair(&result, "password")?);
        }
        let (status, _, text) = self
            .post("", "login?form=auth", read, None, timeout)
            .await?;
        let result = plain_result(status, &text)?;
        let signing = key_pair(&result, "key")?;
        let seq = result
            .get("seq")
            .and_then(Value::as_u64)
            .ok_or_else(|| ApiError::Protocol("no seq in the answer".to_string()))?;

        let Some(password_key) = st.password_key.as_ref() else {
            return Err(ApiError::Protocol("no password key".to_string()));
        };
        let (aes, password) = {
            let mut rng = self
                .rng
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let aes = AesKeys::generate(&mut **rng);
            let password = password_key
                .encrypt_hex(self.cfg.password.as_bytes(), &mut **rng)
                .map_err(|e| ApiError::Protocol(e.to_string()))?;
            (aes, password)
        };
        let payload = json!({"params": {"password": password}, "operation": "login"});
        let body = self.encode(&aes, &signing, seq, &payload)?;

        let (status, cookies, text) = self
            .post("", "login?form=login", body, None, timeout)
            .await?;
        if status == 403 {
            // Another owner session holds on, or the Deco has no attempts left. The login
            // has been counted, so D46's backoff applies.
            return Err(ApiError::Unreachable(
                "the Deco refused the login (HTTP 403); another owner session may be active"
                    .to_string(),
            ));
        }
        let answer = match read_answer(status, &text, &aes) {
            Ok(a) => a,
            Err(Bad::Expired) => {
                return Err(ApiError::Protocol("the login answer was empty".to_string()));
            }
            Err(Bad::Api(e)) => return Err(e),
        };
        match answer.get("error_code").and_then(Value::as_i64) {
            Some(0) => {}
            Some(-5002) => {
                let left = answer
                    .pointer("/result/attemptsAllowed")
                    .and_then(Value::as_u64)
                    .and_then(|n| u32::try_from(n).ok());
                let err = ApiError::WrongPassword {
                    attempts_left: left,
                };
                st.wrong_password = Some(err.clone());
                tracing::error!("the Deco rejected the owner password; not trying again");
                return Err(err);
            }
            other => {
                return Err(ApiError::Protocol(format!(
                    "login error code {}",
                    other.map_or("missing".to_string(), |n| n.to_string())
                )));
            }
        }
        let stok = answer
            .pointer("/result/stok")
            .and_then(Value::as_str)
            .ok_or_else(|| ApiError::Protocol("no stok in the login answer".to_string()))?
            .to_string();
        let cookie = cookies
            .iter()
            .find_map(|c| c.split(';').next()?.trim().strip_prefix("sysauth="))
            .ok_or_else(|| ApiError::Protocol("no session cookie in the login answer".to_string()))?
            .to_string();
        st.session = Some(Session {
            stok: Secret(stok),
            cookie: Secret(cookie),
            aes,
            signing,
            seq,
        });
        self.has_session.store(true, Ordering::Relaxed);
        tracing::debug!("logged in to the Deco");
        Ok(())
    }

    /// One encrypted request on the current session; returns the decrypted `result`.
    async fn send(
        &self,
        st: &State,
        route: &str,
        payload: &Value,
        timeout: Duration,
    ) -> Result<Value, Bad> {
        let Some(s) = st.session.as_ref() else {
            return Err(Bad::Expired);
        };
        let body = self.encode(&s.aes, &s.signing, s.seq, payload)?;
        let (status, _, text) = self
            .post(&s.stok.0, route, body, Some(&s.cookie.0), timeout)
            .await?;
        let answer = read_answer(status, &text, &s.aes)?;
        match answer.get("error_code").and_then(Value::as_i64) {
            Some(0) => Ok(answer.get("result").cloned().unwrap_or(Value::Null)),
            Some(-5002) => Err(Bad::Expired),
            other => Err(ApiError::Protocol(format!(
                "error code {}",
                other.map_or("missing".to_string(), |n| n.to_string())
            ))
            .into()),
        }
    }

    /// Runs a request, logging in first or again when needed (one retry, D46).
    async fn call(&self, route: &str, payload: Value) -> Result<Value, ApiError> {
        let mut st = self.state.lock().await;
        if let Some(e) = &st.wrong_password {
            return Err(e.clone());
        }
        for attempt in 0..2 {
            if st.session.is_none() {
                self.login(&mut st).await?;
            }
            match self.send(&st, route, &payload, self.cfg.timeout).await {
                Ok(v) => return Ok(v),
                Err(Bad::Api(e)) => return Err(e),
                Err(Bad::Expired) => {
                    st.session = None;
                    self.has_session.store(false, Ordering::Relaxed);
                    if attempt == 1 {
                        break;
                    }
                    tracing::debug!("the Deco session ended; logging in again");
                }
            }
        }
        Err(ApiError::Unreachable(
            "the Deco ended the new session at once".to_string(),
        ))
    }
}

#[async_trait]
impl DecoApi for HttpDeco {
    async fn units(&self) -> Result<Vec<DecoUnit>, ApiError> {
        let result = self
            .call(
                "admin/device?form=device_list",
                json!({"operation": "read"}),
            )
            .await?;
        model::parse_units(&result).map_err(|e| ApiError::Protocol(e.to_string()))
    }

    async fn clients(&self, unit: Option<Mac>) -> Result<Vec<Client>, ApiError> {
        // The Deco writes unit MACs with dashes in upper case.
        let device_mac = unit.map_or_else(
            || "default".to_string(),
            |m| m.to_string().replace(':', "-").to_ascii_uppercase(),
        );
        let result = self
            .call(
                "admin/client?form=client_list",
                json!({"operation": "read", "params": {"device_mac": device_mac}}),
            )
            .await?;
        model::parse_clients(&result, unit).map_err(|e| ApiError::Protocol(e.to_string()))
    }

    async fn logout(&self) {
        let Ok(mut st) = tokio::time::timeout(LOGOUT_TIMEOUT, self.state.lock()).await else {
            return;
        };
        if st.session.is_some() {
            // Best effort: the answer does not matter, and the session is forgotten either way.
            let _ = self
                .send(
                    &st,
                    "admin/system?form=logout",
                    &json!({"operation": "logout"}),
                    LOGOUT_TIMEOUT,
                )
                .await;
        }
        st.session = None;
        self.has_session.store(false, Ordering::Relaxed);
    }
}
