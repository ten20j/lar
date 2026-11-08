//! The shared HTTP client: reqwest over rustls with the ring provider, no OpenSSL, no aws-lc-rs.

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

/// Why the HTTP client could not be built.
#[derive(Debug, thiserror::Error)]
pub enum HttpError {
    /// The TLS configuration could not be built (for example rustls rejected the protocol versions).
    #[error("TLS setup failed: {0}")]
    Tls(#[from] rustls::Error),
    /// reqwest refused to build the client, e.g. the platform verifier found no CA certificates.
    #[error("HTTP client setup failed: {0}")]
    Client(#[from] reqwest::Error),
}

/// Installs ring as the process-wide rustls provider. Idempotent.
pub fn install_crypto_provider() {
    // Err means a provider is already installed (ours or someone else's); keeping it is fine.
    let _ = rustls::crypto::ring::default_provider().install_default();
}

/// Builds the shared client.
///
/// No overall request timeout is set: streams are long-lived, so callers set timeouts per request.
pub fn client(opts: &HttpOptions) -> Result<reqwest::Client, HttpError> {
    // reqwest reads rustls's process default provider when it builds, so install it first.
    install_crypto_provider();
    let builder = reqwest::Client::builder()
        .http1_only()
        .connect_timeout(opts.connect_timeout)
        .tcp_keepalive(opts.tcp_keepalive)
        .user_agent(opts.user_agent.as_str());
    let builder = match opts.roots {
        // reqwest's default with `rustls-no-provider` is rustls-platform-verifier.
        Roots::Platform => builder,
        #[cfg(feature = "webpki-roots")]
        Roots::Webpki => builder.tls_backend_preconfigured(webpki_config()?),
    };
    Ok(builder.build()?)
}

/// A rustls config trusting Mozilla's roots. The roots are bare trust anchors rather than full
/// certificates, so reqwest's `tls_certs_only` cannot take them; a preconfigured config can.
#[cfg(feature = "webpki-roots")]
fn webpki_config() -> Result<rustls::ClientConfig, rustls::Error> {
    let roots = rustls::RootCertStore {
        roots: webpki_roots::TLS_SERVER_ROOTS.to_vec(),
    };
    let provider = std::sync::Arc::new(rustls::crypto::ring::default_provider());
    let mut config = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()?
        .with_root_certificates(roots)
        .with_no_client_auth();
    // Matches `http1_only`; a preconfigured config does not get ALPN from reqwest's builder.
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    Ok(config)
}
