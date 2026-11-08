//! `POST /api/services/{domain}/{service}`, shaped like Home Assistant's.

use std::collections::HashMap;

use axum::Json;
use axum::Router;
use axum::body::Bytes;
use axum::extract::{Path, Query, State as AxState};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use lar_plugin_api::{ActionCall, EntityId};
use serde_json::{Map, Value, json};

use crate::ApiState;
use crate::lar_routes::hub_error;
use crate::states::message;

/// The service-call routes.
pub fn routes() -> Router<ApiState> {
    Router::new().route("/api/services/{domain}/{service}", post(call))
}

/// Splits a request body into targets and data, the way HA does: `entity_id` is a string (maybe
/// comma-separated) or a list, and it is removed from the data.
fn split_body(body: &[u8]) -> Result<(Vec<EntityId>, Value), String> {
    let mut data: Map<String, Value> = if body.iter().all(u8::is_ascii_whitespace) {
        Map::new()
    } else {
        match serde_json::from_slice::<Value>(body) {
            Ok(Value::Object(map)) => map,
            Ok(_) => return Err("Data should be a JSON object.".into()),
            Err(_) => return Err("Invalid JSON specified.".into()),
        }
    };
    let mut names: Vec<String> = Vec::new();
    match data.remove("entity_id") {
        None | Some(Value::Null) => {}
        Some(Value::String(s)) => names.extend(s.split(',').map(|p| p.trim().to_string())),
        Some(Value::Array(items)) => {
            for item in items {
                match item {
                    Value::String(s) => names.push(s),
                    _ => return Err("entity_id must be a string or a list of strings.".into()),
                }
            }
        }
        Some(_) => return Err("entity_id must be a string or a list of strings.".into()),
    }
    let mut target = Vec::with_capacity(names.len());
    for name in names.into_iter().filter(|n| !n.is_empty()) {
        match EntityId::new(name.as_str()) {
            Ok(id) => target.push(id),
            Err(_) => return Err(format!("Invalid entity id: {name}")),
        }
    }
    Ok((target, Value::Object(data)))
}

async fn call(
    AxState(state): AxState<ApiState>,
    Path((domain, service)): Path<(String, String)>,
    Query(query): Query<HashMap<String, String>>,
    body: Bytes,
) -> Response {
    let (target, data) = match split_body(&body) {
        Ok(parts) => parts,
        Err(text) => return message(StatusCode::BAD_REQUEST, &text),
    };
    let action = ActionCall {
        domain,
        name: service,
        target,
        data,
    };
    match state.hub.call(action).await {
        // Presence of the key is what counts, as in HA (`?return_response` has no value).
        Ok(value) if query.contains_key("return_response") => {
            Json(json!({ "changed_states": [], "service_response": value })).into_response()
        }
        Ok(_) => Json(json!([])).into_response(),
        Err(e) => hub_error(&e),
    }
}
