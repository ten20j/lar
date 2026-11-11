//! `/ui/presence`: who is home (Phase 4 plan section 5.10). Card UI builds the page.

use axum::Extension;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::Response;
use serde_json::json;

use super::page as render;
use crate::ApiState;
use crate::auth::Session;

/// The "who's home" page. For now a stub that says it is not built yet.
pub(super) async fn page(
    State(_state): State<ApiState>,
    Extension(session): Extension<Session>,
) -> Response {
    render("presence.html", StatusCode::OK, &session, json!({}))
}
