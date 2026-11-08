//! The web UI (D6): plain HTML forms, no JavaScript. Stub: card U3 fills this in, and may add
//! sibling modules under `ui/`.

use axum::Router;

use crate::ApiState;

/// The `/ui/...` routes, merged behind auth by [`crate::router`].
pub fn routes() -> Router<ApiState> {
    Router::new()
}
