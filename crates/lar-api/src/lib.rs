//! Lar's read-only REST API, shaped like Home Assistant's.

pub mod states;
#[cfg(feature = "ui")]
pub mod ui;

use std::net::SocketAddr;
use std::sync::Arc;

use lar_core::StateReader;
use tokio_util::sync::CancellationToken;

/// Why the API could not start. Stub: card G replaces it.
#[derive(Debug, thiserror::Error)]
pub enum ApiError {
    /// Placeholder variant.
    #[error("{0}")]
    Other(String),
}

/// Builds the routes over a state source.
pub fn router(_states: Arc<dyn StateReader>) -> axum::Router {
    todo!("card G")
}

/// Binds, starts serving in a spawned task, and returns once listening.
/// Refuses any non-loopback address: Phase 0 has no authentication.
pub async fn serve(
    _listen: SocketAddr,
    _router: axum::Router,
    _cancel: CancellationToken,
) -> Result<BoundServer, ApiError> {
    todo!("card G")
}

/// A running server.
#[non_exhaustive]
pub struct BoundServer {
    /// The address actually bound (useful with port 0).
    pub local_addr: SocketAddr,
}
