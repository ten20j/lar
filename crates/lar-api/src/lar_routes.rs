//! `/api/lar/plugins` and `/api/lar/automations...`: Lar's own routes.

use axum::Json;
use axum::Router;
use axum::extract::{Path, State as AxState};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use serde_json::{Value, json};

use crate::ApiState;
use crate::hub::{HubError, PluginInfo};
use crate::states::message;

/// Lar's own routes (plugins, automations, runs).
pub fn routes() -> Router<ApiState> {
    Router::new()
        .route("/api/lar/plugins", get(plugins))
        .route("/api/lar/automations", get(automations))
        .route("/api/lar/automations/{id}/runs", get(runs))
        .route("/api/lar/automations/{id}/run", post(run))
}

/// Maps a hub error to its status with a `{"message"}` body.
pub fn hub_error(e: &HubError) -> Response {
    let status = match e {
        HubError::NotFound(_) => StatusCode::NOT_FOUND,
        HubError::Conflict(_) => StatusCode::CONFLICT,
        HubError::BadRequest(_) => StatusCode::BAD_REQUEST,
        HubError::Failed(_) => StatusCode::INTERNAL_SERVER_ERROR,
    };
    message(status, &e.to_string())
}

fn plugin_json(p: &PluginInfo) -> Value {
    // `Health` serializes as {"status", "reason"}; no health at all is null.
    json!({
        "domain": p.domain,
        "configured": p.configured,
        "health": p.health,
        "entities": p.entities,
        "actions": p.actions,
    })
}

async fn plugins(AxState(state): AxState<ApiState>) -> Response {
    let list: Vec<Value> = state.hub.plugins().iter().map(plugin_json).collect();
    Json(list).into_response()
}

async fn automations(AxState(state): AxState<ApiState>) -> Response {
    Json(state.hub.automations()).into_response()
}

async fn runs(AxState(state): AxState<ApiState>, Path(id): Path<String>) -> Response {
    Json(state.hub.runs(&id).await).into_response()
}

async fn run(AxState(state): AxState<ApiState>, Path(id): Path<String>) -> Response {
    match state.hub.run_automation(&id).await {
        Ok(record) => Json(record).into_response(),
        Err(e) => hub_error(&e),
    }
}
