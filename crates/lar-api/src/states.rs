//! The `/api/states` routes (`/api/` itself is open and lives in `lib.rs`).

use axum::Json;
use axum::Router;
use axum::extract::{Path, State as AxState};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::get;

use crate::ApiState;

/// The state routes, without the 404 fallback (the caller adds it).
pub fn routes() -> Router<ApiState> {
    Router::new()
        .route("/api/states", get(all))
        .route("/api/states/{entity_id}", get(one))
}

/// The JSON error body HA uses, `{"message": ...}`.
pub fn message(status: StatusCode, text: &str) -> Response {
    (status, Json(serde_json::json!({ "message": text }))).into_response()
}

/// Fallback for any unknown route.
pub async fn not_found() -> Response {
    message(StatusCode::NOT_FOUND, "Not found.")
}

async fn all(AxState(state): AxState<ApiState>) -> Response {
    // Borrow rather than serialize the `Arc`s, which would need serde's `rc` feature.
    let all = state.hub.states().all();
    let refs: Vec<&lar_plugin_api::State> = all.iter().map(|s| s.as_ref()).collect();
    Json(refs).into_response()
}

async fn one(AxState(state): AxState<ApiState>, Path(entity_id): Path<String>) -> Response {
    match state.hub.states().get(&entity_id) {
        Some(s) => Json(&*s).into_response(),
        None => message(StatusCode::NOT_FOUND, "Entity not found."),
    }
}
