//! `/api/history/period` and `/api/lar/statistics` (Phase 3 plan section 5.10, D38).
//! F0 wrote the route table; card AP fills in the handlers.
// CARD AP: delete this line once the bodies are in.
#![allow(unused_variables)]

use std::collections::HashMap;

use axum::Router;
use axum::extract::{Path, Query, State as AxState};
use axum::response::Response;
use axum::routing::get;

use crate::ApiState;

/// The history routes, behind auth. Without a history reader each answers 404 "History is turned off."
pub fn routes() -> Router<ApiState> {
    Router::new()
        .route("/api/history/period", get(period_default))
        .route("/api/history/period/{start}", get(period_from))
        .route("/api/lar/statistics", get(statistics))
        .route("/api/lar/history/status", get(status))
}

async fn period_default(
    AxState(state): AxState<ApiState>,
    Query(params): Query<HashMap<String, String>>,
) -> Response {
    todo!("card AP")
}

async fn period_from(
    AxState(state): AxState<ApiState>,
    Path(start): Path<String>,
    Query(params): Query<HashMap<String, String>>,
) -> Response {
    todo!("card AP")
}

async fn statistics(
    AxState(state): AxState<ApiState>,
    Query(params): Query<HashMap<String, String>>,
) -> Response {
    todo!("card AP")
}

async fn status(AxState(state): AxState<ApiState>) -> Response {
    todo!("card AP")
}
