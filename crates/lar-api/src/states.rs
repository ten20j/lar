//! The `/api/` and `/api/states` routes.

use std::sync::Arc;

use axum::Json;
use axum::Router;
use axum::extract::{Path, State as AxState};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use lar_core::StateReader;

/// Routes over a state source, without the 404 fallback (the caller adds it).
pub fn routes(states: Arc<dyn StateReader>) -> Router {
    Router::new()
        .route("/api/", get(status))
        .route("/api/states", get(all))
        .route("/api/states/{entity_id}", get(one))
        .with_state(states)
}

/// The JSON error body HA uses, `{"message": ...}`.
pub fn message(status: StatusCode, text: &str) -> Response {
    (status, Json(serde_json::json!({ "message": text }))).into_response()
}

/// Fallback for any unknown route.
pub async fn not_found() -> Response {
    message(StatusCode::NOT_FOUND, "Not found.")
}

async fn status() -> Json<serde_json::Value> {
    Json(serde_json::json!({ "message": "API running." }))
}

async fn all(AxState(states): AxState<Arc<dyn StateReader>>) -> Response {
    // Borrow rather than serialize the `Arc`s, which would need serde's `rc` feature.
    let all = states.all();
    let refs: Vec<&lar_plugin_api::State> = all.iter().map(|s| s.as_ref()).collect();
    Json(refs).into_response()
}

async fn one(
    AxState(states): AxState<Arc<dyn StateReader>>,
    Path(entity_id): Path<String>,
) -> Response {
    match states.get(&entity_id) {
        Some(s) => Json(&*s).into_response(),
        None => message(StatusCode::NOT_FOUND, "Entity not found."),
    }
}
