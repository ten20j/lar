//! The shared HTTP client. Stub: card T implements `install_crypto_provider` and `client`.

use std::time::Duration;

/// Settings for the shared HTTP client.
pub struct HttpOptions {
    /// How long to wait for a TCP connection.
    pub connect_timeout: Duration,
    /// TCP keepalive interval, so dead peers are noticed on long-lived streams.
    pub tcp_keepalive: Duration,
    /// The `User-Agent` header.
    pub user_agent: String,
    /// Where trusted root certificates come from.
    pub roots: Roots,
}

/// Source of trusted root certificates.
pub enum Roots {
    /// The operating system's verifier.
    Platform,
    /// Mozilla's bundled roots.
    #[cfg(feature = "webpki-roots")]
    Webpki,
}

impl Default for HttpOptions {
    fn default() -> Self {
        Self {
            connect_timeout: Duration::from_secs(10),
            tcp_keepalive: Duration::from_secs(60),
            user_agent: format!("lar/{}", env!("CARGO_PKG_VERSION")),
            roots: Roots::Platform,
        }
    }
}

/// Why the HTTP client could not be built. Stub: card T replaces it.
#[derive(Debug, thiserror::Error)]
pub enum HttpError {
    /// Placeholder variant.
    #[error("{0}")]
    Other(String),
}

/// Installs ring as the process-wide rustls provider. Idempotent.
pub fn install_crypto_provider() {
    todo!("card T")
}

/// Builds the shared client.
pub fn client(_opts: &HttpOptions) -> Result<reqwest::Client, HttpError> {
    todo!("card T")
}
