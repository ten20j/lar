//! `/api/history/period` and `/api/lar/statistics` (Phase 3 plan section 5.10, D38).

use std::collections::HashMap;
use std::sync::Arc;

use axum::Json;
use axum::Router;
use axum::extract::{Path, Query, State as AxState};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use jiff::{SignedDuration, Timestamp};
use lar_history::{HistoryError, HistoryReader, Period, PeriodQuery, PeriodState, StatsQuery};
use serde_json::{Value, json};

use crate::ApiState;
use crate::states::message;

/// A boxed early answer: `Response` is too big for clippy to allow in `Err`.
type Rej = Box<Response>;

const BAD_TIME: &str = "use an RFC 3339 time such as 2026-11-08T00:00:00Z";
const DAY: SignedDuration = SignedDuration::from_hours(24);

/// The history routes, behind auth. Without a history reader each answers 404 "History is turned off."
pub fn routes() -> Router<ApiState> {
    Router::new()
        .route("/api/history/period", get(period_default))
        .route("/api/history/period/{start}", get(period_from))
        .route("/api/lar/statistics", get(statistics))
        .route("/api/lar/history/status", get(status))
}

fn bad(text: &str) -> Rej {
    Box::new(message(StatusCode::BAD_REQUEST, text))
}

/// The reader, or the 404 every route answers while history is off.
fn reader(state: &ApiState) -> Result<Arc<dyn HistoryReader>, Rej> {
    state
        .hub
        .history()
        .ok_or_else(|| Box::new(message(StatusCode::NOT_FOUND, "History is turned off.")))
}

fn error_response(e: &HistoryError) -> Response {
    let status = match e {
        HistoryError::NotFound(_) => StatusCode::NOT_FOUND,
        HistoryError::BadQuery(_) | HistoryError::TooLarge(_) => StatusCode::BAD_REQUEST,
        HistoryError::Closed => StatusCode::SERVICE_UNAVAILABLE,
        HistoryError::Backend(_) | HistoryError::Corrupt(_) => StatusCode::INTERNAL_SERVER_ERROR,
    };
    message(status, &e.to_string())
}

fn parse_time(text: &str) -> Result<Timestamp, Rej> {
    // An unescaped `+` in a query string arrives as a space; an offset never contains one.
    let text = text.trim().replace(' ', "+");
    text.parse::<Timestamp>().map_err(|_| bad(BAD_TIME))
}

/// A time parameter, or `default` when absent.
fn time_param(
    params: &HashMap<String, String>,
    key: &str,
    default: Timestamp,
) -> Result<Timestamp, Rej> {
    params.get(key).map_or(Ok(default), |v| parse_time(v))
}

fn ids_param(params: &HashMap<String, String>, key: &str) -> Result<Vec<String>, Rej> {
    let ids: Vec<String> = params
        .get(key)
        .map(|v| {
            v.split(',')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    if ids.is_empty() {
        return Err(bad(&format!("{key} is required.")));
    }
    Ok(ids)
}

/// A flag is on when present, unless spelled `false` or `0`.
fn flag(params: &HashMap<String, String>, key: &str) -> bool {
    params
        .get(key)
        .is_some_and(|v| !matches!(v.as_str(), "false" | "0"))
}

async fn period_default(
    AxState(state): AxState<ApiState>,
    Query(params): Query<HashMap<String, String>>,
) -> Response {
    let start = Timestamp::now().checked_sub(DAY).unwrap_or(Timestamp::MIN);
    period(&state, Ok(start), &params).await
}

async fn period_from(
    AxState(state): AxState<ApiState>,
    Path(start): Path<String>,
    Query(params): Query<HashMap<String, String>>,
) -> Response {
    period(&state, parse_time(&start), &params).await
}

/// `start` arrives unparsed-or-failed so that "history is off" still wins over a bad time.
async fn period(
    state: &ApiState,
    start: Result<Timestamp, Rej>,
    params: &HashMap<String, String>,
) -> Response {
    let history = match reader(state) {
        Ok(h) => h,
        Err(r) => return *r,
    };
    let query = match start.and_then(|s| period_query(s, params)) {
        Ok(q) => q,
        Err(r) => return *r,
    };
    let minimal = flag(params, "minimal_response");
    let no_attributes = flag(params, "no_attributes");
    match history.period(query).await {
        Ok(lists) => {
            let out: Vec<Vec<Value>> = lists
                .iter()
                .map(|list| {
                    list.iter()
                        .enumerate()
                        .map(|(i, s)| state_json(s, minimal && i > 0, no_attributes))
                        .collect()
                })
                .collect();
            Json(out).into_response()
        }
        Err(e) => error_response(&e),
    }
}

fn period_query(start: Timestamp, params: &HashMap<String, String>) -> Result<PeriodQuery, Rej> {
    let entity_ids = ids_param(params, "filter_entity_id")?;
    let default_end = start.checked_add(DAY).unwrap_or(Timestamp::MAX);
    let end = time_param(params, "end_time", default_end)?;
    if end < start {
        return Err(bad("end_time is before the start."));
    }
    Ok(PeriodQuery {
        entity_ids,
        start,
        end,
    })
}

fn state_json(s: &PeriodState, minimal: bool, no_attributes: bool) -> Value {
    if minimal {
        return json!({ "state": s.state, "last_changed": s.last_changed.to_string() });
    }
    let attributes = if no_attributes {
        Value::Object(Default::default())
    } else {
        Value::Object(s.attributes.clone())
    };
    json!({
        "entity_id": s.entity_id,
        "state": s.state,
        "attributes": attributes,
        "last_changed": s.last_changed.to_string(),
        "last_updated": s.last_changed.to_string(),
    })
}

async fn statistics(
    AxState(state): AxState<ApiState>,
    Query(params): Query<HashMap<String, String>>,
) -> Response {
    let history = match reader(&state) {
        Ok(h) => h,
        Err(r) => return *r,
    };
    let (query, step_ms) = match stats_query(&params) {
        Ok(q) => q,
        Err(r) => return *r,
    };
    match history.statistics(query).await {
        Ok(series) => {
            let mut out = serde_json::Map::new();
            for (id, rows) in series {
                let rows: Vec<Value> = rows
                    .iter()
                    .map(|r| {
                        let start = r.start.as_millisecond();
                        json!({
                            "start": start,
                            "end": start + step_ms,
                            "mean": r.mean,
                            "min": r.min,
                            "max": r.max,
                        })
                    })
                    .collect();
                out.insert(id, Value::Array(rows));
            }
            Json(Value::Object(out)).into_response()
        }
        Err(e) => error_response(&e),
    }
}

/// The query, and the span of one row in milliseconds.
fn stats_query(params: &HashMap<String, String>) -> Result<(StatsQuery, i64), Rej> {
    let entity_ids = ids_param(params, "statistic_id")?;
    let (period, step_ms) = match params.get("period").map(String::as_str) {
        None | Some("hour") => (Period::Hour, 3_600_000),
        Some("5minute") => (Period::FiveMinutes, 300_000),
        Some(_) => return Err(bad("Lar keeps 5minute and hour statistics")),
    };
    let now = Timestamp::now();
    let start = time_param(
        params,
        "start_time",
        now.checked_sub(DAY).unwrap_or(Timestamp::MIN),
    )?;
    let end = time_param(params, "end_time", now)?;
    if end < start {
        return Err(bad("end_time is before start_time."));
    }
    Ok((
        StatsQuery {
            entity_ids,
            period,
            start,
            end,
        },
        step_ms,
    ))
}

async fn status(AxState(state): AxState<ApiState>) -> Response {
    let history = match reader(&state) {
        Ok(h) => h,
        Err(r) => return *r,
    };
    match history.status().await {
        Ok(s) => Json(json!({
            "path": s.path.display().to_string(),
            "bytes": s.bytes,
            "wal_bytes": s.wal_bytes,
            "series": s.series,
            "growth_per_day": s.growth_per_day,
            "write_errors": s.write_errors,
            "last_write": s.last_write.map(|t| t.to_string()),
            "gaps": s.gaps.iter()
                .map(|(from, to)| json!({ "from": from.to_string(), "to": to.to_string() }))
                .collect::<Vec<_>>(),
        }))
        .into_response(),
        Err(e) => error_response(&e),
    }
}
