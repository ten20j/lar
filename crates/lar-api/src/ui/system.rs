//! The System page at `/ui/system` (card SY rewrites it). For now it is a copy of the old status page.

use axum::Extension;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::Response;
use serde_json::{Value, json};

use super::{
    alarm, automation_json, history, local, page, plugin_json, presence, state_label, utc,
};
use crate::ApiState;
use crate::auth::Session;

pub(super) async fn render(
    State(state): State<ApiState>,
    Extension(session): Extension<Session>,
) -> Response {
    let plugins: Vec<Value> = state.hub.plugins().iter().map(plugin_json).collect();
    let automations: Vec<Value> = state
        .hub
        .automations()
        .iter()
        .map(automation_json)
        .collect();
    let entities: Vec<Value> = state
        .hub
        .states()
        .all()
        .iter()
        .map(|s| {
            json!({
                "id": s.entity_id.as_str(),
                "state": s.state,
                "label": state_label(s),
                "changed": local(s.last_changed),
                "changed_utc": utc(s.last_changed),
            })
        })
        .collect();
    let history = match state.hub.history() {
        Some(h) => Some(history::status_json(h.as_ref(), &jiff::tz::TimeZone::system()).await),
        None => None,
    };
    let all_states = state.hub.states().all();
    let home = presence::home_line(&all_states);
    let alarm_line = alarm::status_line(&all_states, &jiff::tz::TimeZone::system());
    page(
        &state,
        "system.html",
        StatusCode::OK,
        &session,
        json!({
            "plugins": plugins,
            "automations": automations,
            "entities": entities,
            "history": history,
            "home": home,
            "alarm_line": alarm_line,
        }),
    )
}
