//! The real Deco over HTTP: login, encrypted requests, session handling (Phase 4 plan sections
//! 2.2 and 5.8; D46, D47). Bodies: card SE.

use std::fmt;
use std::time::Duration;

use async_trait::async_trait;

use crate::crypto::Random;
use crate::model::{Client, DecoUnit, Mac};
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

/// The real Deco over HTTP.
pub struct HttpDeco {
    // Filled in by card SE: client, cfg, limits, tokio::sync::Mutex<State>, Mutex<Box<dyn Random>>.
    _http: reqwest::Client,
    _cfg: SessionConfig,
    _limits: LoginLimits,
    _rng: std::sync::Mutex<Box<dyn Random>>,
}

impl HttpDeco {
    /// A session that has not logged in yet.
    pub fn new(
        http: reqwest::Client,
        cfg: SessionConfig,
        limits: LoginLimits,
        rng: Box<dyn Random>,
    ) -> Self {
        Self {
            _http: http,
            _cfg: cfg,
            _limits: limits,
            _rng: std::sync::Mutex::new(rng),
        }
    }

    /// How many logins this session has sent (for tests and the status page).
    pub fn logins(&self) -> u32 {
        todo!("card SE")
    }
}

#[async_trait]
impl DecoApi for HttpDeco {
    async fn units(&self) -> Result<Vec<DecoUnit>, ApiError> {
        todo!("card SE")
    }

    async fn clients(&self, _unit: Option<Mac>) -> Result<Vec<Client>, ApiError> {
        todo!("card SE")
    }

    async fn logout(&self) {
        todo!("card SE")
    }
}
