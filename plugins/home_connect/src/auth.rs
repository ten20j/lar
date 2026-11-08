//! Device-flow sign-in and token refresh (OAuth device flow, D3).
//!
//! Tokens live in the plugin's kv store under `tokens`. Refreshes are serialized by one async
//! mutex, so a burst of calls that all see an expired token trigger a single refresh.
//! See <https://api-docs.home-connect.com/authorization/>.

use std::fmt;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use lar_plugin_api::{Ctx, Health, PluginError, Redactor};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::time::Instant;
use tracing::{info, warn};

use crate::Inner;
use crate::api::{DeviceAuth, DevicePoll, HcApi, HcError, Secret, Tokens};
use crate::config::HomeConnectConfig;

const KV_KEY: &str = "tokens";
/// Refresh when less than this is left on the access token.
const REFRESH_MARGIN_SECS: i64 = 3600;

/// Why a Home Connect operation failed.
#[derive(Debug)]
pub(crate) enum Fail {
    /// There are no usable tokens.
    NotSignedIn,
    /// The cloud answered with an error, or did not answer.
    Api(HcError),
    /// Anything else, already worded for the user.
    Other(String),
}

impl Fail {
    /// A 429's `Retry-After`, if any.
    pub fn retry_after(&self) -> Option<Duration> {
        match self {
            Fail::Api(e) => e.retry_after,
            _ => None,
        }
    }
}

impl fmt::Display for Fail {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Fail::NotSignedIn => f.write_str(crate::NOT_SIGNED_IN),
            Fail::Api(e) if e.description.is_empty() => f.write_str(&e.key),
            Fail::Api(e) => write!(f, "{}: {}", e.key, e.description),
            Fail::Other(s) => f.write_str(s),
        }
    }
}

/// The tokens as kept in kv. `Debug` is safe: [`Secret`] redacts itself.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct StoredTokens {
    /// For `Authorization: Bearer`.
    pub access_token: Secret,
    /// Used to get the next access token.
    pub refresh_token: Option<Secret>,
    /// Unix seconds when the access token stops working.
    pub expires_at: i64,
}

struct AuthState {
    loaded: bool,
    tokens: Option<StoredTokens>,
}

/// Holds the tokens and every secret value seen, for redaction.
pub(crate) struct Auth {
    state: tokio::sync::Mutex<AuthState>,
    secrets: Mutex<Vec<String>>,
}

impl Auth {
    /// Starts with `client_secret` registered for redaction.
    pub fn new(client_secret: &str) -> Self {
        Self {
            state: tokio::sync::Mutex::new(AuthState {
                loaded: false,
                tokens: None,
            }),
            secrets: Mutex::new(vec![client_secret.to_string()]),
        }
    }

    fn remember(&self, value: &str) {
        let mut g = self.secrets.lock().unwrap_or_else(PoisonError::into_inner);
        if !g.iter().any(|s| s == value) {
            g.push(value.to_string());
        }
    }

    fn remember_tokens(&self, t: &StoredTokens) {
        self.remember(t.access_token.expose());
        if let Some(r) = &t.refresh_token {
            self.remember(r.expose());
        }
    }

    /// Replaces every known secret in `text` with `<secret>`.
    pub fn redact(&self, text: &str) -> String {
        let values = self
            .secrets
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        Redactor::new(values).apply(text)
    }

    /// Registers a one-off secret (a device code) for redaction.
    pub fn remember_secret(&self, value: &str) {
        self.remember(value);
    }

    async fn ensure_loaded(&self, ctx: &Ctx, st: &mut AuthState) {
        if st.loaded {
            return;
        }
        match ctx.kv_get_json::<Option<StoredTokens>>(KV_KEY).await {
            Ok(t) => {
                st.tokens = t.flatten();
                st.loaded = true;
            }
            Err(e) => warn!(error = %e, "could not read stored Home Connect tokens"),
        }
        if let Some(t) = &st.tokens {
            self.remember_tokens(t);
        }
    }

    /// True when tokens are stored.
    pub async fn has_tokens(&self, ctx: &Ctx) -> bool {
        let mut st = self.state.lock().await;
        self.ensure_loaded(ctx, &mut st).await;
        st.tokens.is_some()
    }

    /// Saves freshly issued tokens (after sign-in).
    pub async fn store(&self, ctx: &Ctx, t: &Tokens) {
        let mut st = self.state.lock().await;
        let stored = StoredTokens {
            access_token: t.access_token.clone(),
            refresh_token: t.refresh_token.clone(),
            expires_at: ctx.now().as_second() + i64::try_from(t.expires_in).unwrap_or(0),
        };
        self.install(ctx, &mut st, Some(stored));
    }

    fn install(&self, ctx: &Ctx, st: &mut AuthState, tokens: Option<StoredTokens>) {
        if let Some(t) = &tokens {
            self.remember_tokens(t);
        }
        ctx.kv_put_json(KV_KEY, &tokens);
        st.tokens = tokens;
        st.loaded = true;
    }

    async fn do_refresh(
        &self,
        ctx: &Ctx,
        api: &HcApi,
        cfg: &HomeConnectConfig,
        st: &mut AuthState,
    ) -> Result<(), Fail> {
        let Some(old) = st.tokens.clone() else {
            return Err(Fail::NotSignedIn);
        };
        let Some(rt) = old.refresh_token.clone() else {
            self.install(ctx, st, None);
            return Err(Fail::NotSignedIn);
        };
        match api.refresh(&cfg.client_secret, rt.expose()).await {
            Ok(t) => {
                let stored = StoredTokens {
                    access_token: t.access_token,
                    refresh_token: t.refresh_token.or(Some(rt)),
                    expires_at: ctx.now().as_second() + i64::try_from(t.expires_in).unwrap_or(0),
                };
                self.install(ctx, st, Some(stored));
                Ok(())
            }
            Err(e) if e.key == "invalid_grant" || e.status == 400 || e.status == 401 => {
                warn!(key = %e.key, "Home Connect refused the refresh token; signing out");
                self.install(ctx, st, None);
                Err(Fail::NotSignedIn)
            }
            Err(e) => Err(Fail::Api(e)),
        }
    }

    /// A valid access token, refreshing first when less than an hour is left.
    pub async fn access_token(
        &self,
        ctx: &Ctx,
        api: &HcApi,
        cfg: &HomeConnectConfig,
    ) -> Result<Secret, Fail> {
        let mut st = self.state.lock().await;
        self.ensure_loaded(ctx, &mut st).await;
        let Some(t) = st.tokens.clone() else {
            return Err(Fail::NotSignedIn);
        };
        let left = t.expires_at - ctx.now().as_second();
        if left < REFRESH_MARGIN_SECS {
            match self.do_refresh(ctx, api, cfg, &mut st).await {
                Ok(()) => {}
                // The old token still works for now; try again on the next call.
                Err(Fail::Api(e)) if left > 0 => {
                    warn!(error = %e.key, "token refresh failed; using the current token");
                }
                Err(e) => return Err(e),
            }
        }
        st.tokens
            .as_ref()
            .map(|t| t.access_token.clone())
            .ok_or(Fail::NotSignedIn)
    }

    /// Called after a 401 with `rejected`: refreshes unless someone else already did.
    pub async fn refresh_after_401(
        &self,
        ctx: &Ctx,
        api: &HcApi,
        cfg: &HomeConnectConfig,
        rejected: &Secret,
    ) -> Result<(), Fail> {
        let mut st = self.state.lock().await;
        let current = st.tokens.as_ref().map(|t| t.access_token.clone());
        match current {
            None => Err(Fail::NotSignedIn),
            Some(c) if c != *rejected => Ok(()),
            Some(_) => self.do_refresh(ctx, api, cfg, &mut st).await,
        }
    }
}

impl Inner {
    /// `home_connect.login`: starts the device flow and polls for approval in the background.
    pub(crate) async fn login(self: &Arc<Self>, ctx: &Ctx) -> Result<Value, PluginError> {
        let da = self
            .api
            .device_start(&self.config.client_id, &self.config.scope)
            .await
            .map_err(|e| self.plugin_err(&Fail::Api(e)))?;
        self.auth.remember_secret(da.device_code.expose());
        let url = da
            .verification_uri_complete
            .clone()
            .unwrap_or_else(|| da.verification_uri.clone());
        ctx.set_health(Health::Degraded(format!(
            "waiting for sign-in at {}",
            da.verification_uri
        )));
        let reply = json!({"url": url, "code": da.user_code, "expires_in": da.expires_in});
        let this = self.clone();
        let task_ctx = ctx.clone();
        let handle = tokio::spawn(async move { this.poll_login(task_ctx, da).await });
        let previous = self
            .login_task
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .replace(handle);
        if let Some(old) = previous {
            old.abort();
        }
        Ok(reply)
    }

    async fn poll_login(self: Arc<Self>, ctx: Ctx, da: DeviceAuth) {
        let mut interval = self
            .timings
            .poll_interval
            .unwrap_or(Duration::from_secs(da.interval.max(1)));
        let deadline = Instant::now() + Duration::from_secs(da.expires_in);
        loop {
            tokio::select! {
                () = ctx.cancelled() => return,
                () = tokio::time::sleep(interval) => {}
            }
            if Instant::now() >= deadline {
                ctx.set_health(Health::Down(
                    "not signed in: the sign-in code expired; press Connect again".into(),
                ));
                return;
            }
            let polled = self
                .api
                .device_poll(
                    &self.config.client_id,
                    &self.config.client_secret,
                    da.device_code.expose(),
                )
                .await;
            match polled {
                Ok(DevicePoll::Pending) => {}
                Ok(DevicePoll::SlowDown) => interval += Duration::from_secs(5),
                Ok(DevicePoll::Tokens(t)) => {
                    self.auth.store(&ctx, &t).await;
                    info!("Home Connect sign-in approved");
                    ctx.set_health(Health::Degraded("signed in; connecting".into()));
                    self.wake.notify_one();
                    return;
                }
                Err(e) if e.key == "access_denied" || e.key == "expired_token" => {
                    let why = if e.key == "access_denied" {
                        "sign-in was denied"
                    } else {
                        "the sign-in code expired"
                    };
                    ctx.set_health(Health::Down(format!(
                        "not signed in: {why}; press Connect again"
                    )));
                    return;
                }
                // A rejected client or grant can never succeed by retrying; say why and stop.
                Err(e)
                    if matches!(
                        e.key.as_str(),
                        "invalid_client"
                            | "unauthorized_client"
                            | "invalid_grant"
                            | "invalid_request"
                    ) =>
                {
                    warn!(key = %e.key, status = e.status, "sign-in rejected; giving up");
                    let hint = if e.key == "invalid_client" {
                        "Home Connect rejected the client id or secret; check both on \
                         developer.home-connect.com, save them again, then press Connect"
                    } else {
                        "Home Connect rejected the sign-in; press Connect again"
                    };
                    ctx.set_health(Health::Down(format!("not signed in: {hint} ({})", e.key)));
                    return;
                }
                Err(e) => warn!(key = %e.key, status = e.status, "sign-in poll failed; retrying"),
            }
        }
    }
}
