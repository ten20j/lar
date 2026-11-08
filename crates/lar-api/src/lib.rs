//! Lar's read-only REST API, shaped like Home Assistant's.

pub mod states;
#[cfg(feature = "ui")]
pub mod ui;

use std::net::SocketAddr;
use std::sync::Arc;

use lar_core::StateReader;
use tokio::net::TcpListener;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

/// Why the API could not start.
#[derive(Debug, thiserror::Error)]
pub enum ApiError {
    /// Phase 0 has no authentication, so only loopback addresses are allowed.
    #[error("refusing to listen on {0}: the API has no authentication, use a loopback address")]
    NotLoopback(SocketAddr),
    /// The socket could not be bound.
    #[error("cannot bind the API socket: {0}")]
    Bind(#[source] std::io::Error),
}

/// Builds the routes over a state source.
pub fn router(states: Arc<dyn StateReader>) -> axum::Router {
    // Card U's UI routes merge here, before the fallback.
    states::routes(states).fallback(states::not_found)
}

/// Binds, starts serving in a spawned task, and returns once listening.
/// Refuses any non-loopback address: Phase 0 has no authentication.
pub async fn serve(
    listen: SocketAddr,
    router: axum::Router,
    cancel: CancellationToken,
) -> Result<BoundServer, ApiError> {
    if !listen.ip().is_loopback() {
        return Err(ApiError::NotLoopback(listen));
    }
    let listener = TcpListener::bind(listen).await.map_err(ApiError::Bind)?;
    let local_addr = listener.local_addr().map_err(ApiError::Bind)?;
    let task = tokio::spawn(async move {
        let result = axum::serve(listener, router)
            .with_graceful_shutdown(cancel.cancelled_owned())
            .await;
        // Nothing can act on a serve error here; the caller only sees the task end.
        drop(result);
    });
    Ok(BoundServer { local_addr, task })
}

/// A running server.
pub struct BoundServer {
    /// The address actually bound (useful with port 0).
    pub local_addr: SocketAddr,
    task: JoinHandle<()>,
}

impl BoundServer {
    /// Waits until the server has stopped, which happens after cancellation.
    pub async fn wait(self) {
        // A panicked server task has nothing more to report than "stopped".
        drop(self.task.await);
    }
}
