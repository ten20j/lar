//! Lar's REST API and web UI, shaped like Home Assistant's (Phase 1 plan section 5.7).
//!
//! F0b wrote this file in full: the route table below is the final one, so cards U1, U2 and U3
//! only fill in the modules it merges. Nothing here knows about plugins or automations; it talks
//! to the running program through [`hub::Hub`].

pub mod auth;
pub mod history;
pub mod hub;
pub mod lar_routes;
pub mod services;
pub mod states;
#[cfg(feature = "testing")]
pub mod testing;
#[cfg(feature = "ui")]
pub mod ui;

use std::net::SocketAddr;
use std::sync::Arc;

use axum::Json;
use axum::Router;
use axum::response::Redirect;
use axum::routing::get;
use tokio::net::TcpListener;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

pub use hub::{Hub, HubError, LiveRun, PluginFileView, PluginForm, PluginInfo, SaveOutcome};

/// Why the API could not start.
#[derive(Debug, thiserror::Error)]
pub enum ApiError {
    /// The socket could not be bound.
    #[error("cannot bind the API socket: {0}")]
    Bind(#[source] std::io::Error),
}

/// What every handler can reach.
#[derive(Clone)]
pub struct ApiState {
    /// The running program.
    pub hub: Arc<dyn Hub>,
    /// Logins, sessions and the API token.
    pub auth: Arc<auth::Auth>,
}

/// /api/ (open), the other /api routes and /ui (both behind auth), /login, /logout, /setup; "/" redirects to /ui/.
pub fn router(state: ApiState) -> Router {
    let protected = Router::new()
        .merge(states::routes())
        .merge(services::routes())
        .merge(lar_routes::routes())
        .merge(history::routes());
    #[cfg(feature = "ui")]
    let protected = protected.merge(ui::routes());
    // The stylesheet, script, icon and manifest hold nothing private (D122), so they sit outside
    // the auth layer.
    #[cfg(feature = "ui")]
    let public_ui = ui::assets::routes();
    let protected = protected.route_layer(axum::middleware::from_fn_with_state(
        state.clone(),
        auth::require_auth,
    ));
    let app = Router::new()
        .route("/api/", get(api_root))
        .route("/", get(|| async { Redirect::to("/ui/") }))
        .merge(auth::routes());
    #[cfg(feature = "ui")]
    let app = app.merge(public_ui);
    app.merge(protected)
        .fallback(states::not_found)
        .with_state(state)
}

async fn api_root() -> Json<serde_json::Value> {
    Json(serde_json::json!({ "message": "API running." }))
}

/// Binds, starts serving in a spawned task, and returns once listening.
/// Serves with `ConnectInfo<SocketAddr>` (the login throttle needs the peer address) and logs a
/// warning when not bound to a loopback address, since the UI and API then travel unencrypted.
pub async fn serve(
    listen: SocketAddr,
    router: Router,
    cancel: CancellationToken,
) -> Result<BoundServer, ApiError> {
    if !listen.ip().is_loopback() {
        tracing::warn!(%listen, "the API is reachable from the network and has no TLS");
    }
    let listener = TcpListener::bind(listen).await.map_err(ApiError::Bind)?;
    let local_addr = listener.local_addr().map_err(ApiError::Bind)?;
    let task = tokio::spawn(async move {
        let result = axum::serve(
            listener,
            router.into_make_service_with_connect_info::<SocketAddr>(),
        )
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
