//! `/api/lar/plugins` and `/api/lar/automations...`. Stub: card U2 fills this in.

use axum::Router;

use crate::ApiState;

/// Lar's own routes (plugins, automations, runs).
pub fn routes() -> Router<ApiState> {
    Router::new()
}
