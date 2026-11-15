//! The entity page and its call form (`/ui/entities/{id}`). Moved out of `mod.rs` unchanged.

use std::collections::HashMap;

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Redirect, Response};
use axum::{Extension, Form};
use lar_plugin_api::ActionCall;
use serde_json::{Value, json};

use super::{
    controls, csrf_ok, display_name, entity_owner, error_page, forbidden, history,
    hub_error_status, local, page, percent_encode, state_label, utc, words_for,
};
use crate::ApiState;
use crate::auth::Session;

// ---- entities ----

/// The `next` value of a call form, if it is safe to redirect to: a path under `/ui/` with no
/// `//`, no `\` and no control characters (ASCII below 0x20, or 0x7f). Anything else is `None`.
fn safe_next(next: Option<&str>) -> Option<&str> {
    let next = next?;
    let ok = next.starts_with("/ui/")
        && !next.contains("//")
        && !next.contains('\\')
        && !next.chars().any(|c| c < ' ' || c == '\u{7f}');
    ok.then_some(next)
}

async fn entity_page(
    state: &ApiState,
    session: &Session,
    entity_id: &str,
    hist: &history::Params,
    status: StatusCode,
    done: Option<String>,
    error: Option<String>,
) -> Response {
    let Some(st) = state.hub.states().get(entity_id) else {
        return error_page(state, session, StatusCode::NOT_FOUND, "No such entity.");
    };
    let owner = entity_owner(state, entity_id);
    let actions = owner
        .as_ref()
        .map(|p| p.actions.clone())
        .unwrap_or_default();
    let controls: Vec<Value> = controls::controls_for(&st, &actions)
        .iter()
        .map(controls::Control::to_json)
        .collect();
    let attributes: Vec<Value> = st
        .attributes
        .iter()
        .map(|(k, v)| json!({ "name": k, "value": v.to_string() }))
        .collect();
    let history = match state.hub.history() {
        Some(h) => {
            let base = format!("/ui/entities/{}", percent_encode(entity_id));
            let tz = jiff::tz::TimeZone::system();
            let words = words_for(&st.attributes);
            Some(
                history::section(
                    h.as_ref(),
                    entity_id,
                    hist,
                    jiff::Timestamp::now(),
                    &tz,
                    &base,
                    words,
                )
                .await,
            )
        }
        None => None,
    };
    page(
        state,
        "entity.html",
        status,
        session,
        json!({
            "history": history,
            "e": {
                "id": st.entity_id.as_str(),
                "name": display_name(&st),
                "state": st.state,
                "label": state_label(&st),
                "changed": local(st.last_changed),
                "changed_utc": utc(st.last_changed),
                "updated": local(st.last_updated),
                "updated_utc": utc(st.last_updated),
                "owner": owner.map(|p| p.domain),
            },
            "attributes": attributes,
            "controls": controls,
            "done": done,
            "error": error,
        }),
    )
}

pub(super) async fn entity(
    State(state): State<ApiState>,
    Extension(session): Extension<Session>,
    Path(entity_id): Path<String>,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    let hist = match history::parse_params(&query) {
        Ok(p) => p,
        Err(e) => return error_page(&state, &session, StatusCode::BAD_REQUEST, &e),
    };
    entity_page(
        &state,
        &session,
        &entity_id,
        &hist,
        StatusCode::OK,
        query.get("done").cloned(),
        None,
    )
    .await
}

pub(super) async fn entity_call(
    State(state): State<ApiState>,
    Extension(session): Extension<Session>,
    Path(entity_id): Path<String>,
    Form(form): Form<HashMap<String, String>>,
) -> Response {
    if !csrf_ok(&session, &form) {
        return forbidden();
    }
    let Some(st) = state.hub.states().get(&entity_id) else {
        return error_page(&state, &session, StatusCode::NOT_FOUND, "No such entity.");
    };
    let actions = entity_owner(&state, &entity_id)
        .map(|p| p.actions)
        .unwrap_or_default();
    let plain = history::Params::default();
    let bad = |text: String| {
        entity_page(
            &state,
            &session,
            &entity_id,
            &plain,
            StatusCode::BAD_REQUEST,
            None,
            Some(text),
        )
    };
    let action = form.get("action").map_or("", String::as_str);
    let Some(control) = controls::controls_for(&st, &actions)
        .into_iter()
        .find(|c| c.action == action)
    else {
        return bad(format!("This entity has no control for \"{action}\".")).await;
    };
    let data = match controls::parse_submission(
        &control,
        form.get("v").map(String::as_str),
        form.get("data").map(String::as_str),
    ) {
        Ok(d) => d,
        Err(e) => return bad(e).await,
    };
    // A control exists only for `domain.name` actions, so the split cannot fail.
    let (domain, name) = action.split_once('.').unwrap_or((action, ""));
    let call = ActionCall {
        domain: domain.to_owned(),
        name: name.to_owned(),
        target: vec![st.entity_id.clone()],
        data,
    };
    match state.hub.call(call).await {
        Ok(_) => {
            let to = match safe_next(form.get("next").map(String::as_str)) {
                Some(path) => {
                    // `done=` goes into the query, before any `#row-…` fragment, so the
                    // browser lands back on the row that was tapped.
                    let (path, frag) = path.split_once('#').map_or((path, ""), |(p, f)| (p, f));
                    let sep = if path.contains('?') { '&' } else { '?' };
                    let hash = if frag.is_empty() { "" } else { "#" };
                    format!("{path}{sep}done={}{hash}{frag}", percent_encode(action))
                }
                None => format!(
                    "/ui/entities/{}?done={}",
                    percent_encode(&entity_id),
                    percent_encode(action)
                ),
            };
            Redirect::to(&to).into_response()
        }
        Err(e) => {
            entity_page(
                &state,
                &session,
                &entity_id,
                &history::Params::default(),
                hub_error_status(&e),
                None,
                Some(e.to_string()),
            )
            .await
        }
    }
}
