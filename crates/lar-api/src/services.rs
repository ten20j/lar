//! `POST /api/services/{domain}/{service}`. Stub: card U2 fills this in.

use axum::Router;

use crate::ApiState;

/// The service-call routes.
pub fn routes() -> Router<ApiState> {
    Router::new()
}
