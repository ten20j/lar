//! `/ui/alarm`: the alarm page (Phase 7 plan, section 5.9 and D111).
//!
//! The page only reads hub states (the first `alarm_control_panel.*` entity and its attributes,
//! section 5.5) and acts through `Hub::call`. It never knows how the alarm plugin works.

use std::collections::HashMap;
use std::sync::Arc;

use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Redirect, Response};
use axum::{Extension, Form};
use jiff::Timestamp;
use jiff::tz::TimeZone;
use lar_plugin_api::{ActionCall, EntityId, State as EntityState};
use serde_json::{Value, json};

use super::{csrf_ok, error_page, forbidden, hub_error_status, page as render};
use crate::ApiState;
use crate::auth::Session;
use crate::hub::HubError;

/// Who is acting, as the alarm's history shows it (D103).
const CHANGED_BY: &str = "web UI";

/// The panel: the first `alarm_control_panel.*` entity, by id.
pub(super) fn panel(states: &[Arc<EntityState>]) -> Option<Arc<EntityState>> {
    states
        .iter()
        .filter(|s| s.entity_id.as_str().starts_with("alarm_control_panel."))
        .min_by(|a, b| a.entity_id.as_str().cmp(b.entity_id.as_str()))
        .cloned()
}

fn text_attr<'a>(s: &'a EntityState, key: &str) -> Option<&'a str> {
    s.attributes
        .get(key)
        .and_then(Value::as_str)
        .filter(|v| !v.is_empty())
}

fn list_attr(s: &EntityState, key: &str) -> Vec<String> {
    s.attributes
        .get(key)
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

/// "Armed away", "Arming away", "Entry delay"...: the panel's state in words.
fn headline(s: &EntityState) -> String {
    let mode = text_attr(s, "mode");
    match s.state.as_str() {
        "disarmed" => "Disarmed".to_owned(),
        "arming" => mode.map_or_else(|| "Arming".to_owned(), |m| format!("Arming {m}")),
        "pending" => "Entry delay".to_owned(),
        "triggered" => "Triggered".to_owned(),
        other => match other.strip_prefix("armed_") {
            Some(m) => format!("Armed {m}"),
            None => other.to_owned(),
        },
    }
}

/// The CSS class that colours the headline.
fn tone(state: &str) -> &'static str {
    match state {
        "disarmed" => "ok",
        "arming" | "pending" => "warn",
        "triggered" => "bad",
        _ => "",
    }
}

/// What the end time means in each state, so the page can say it in words.
fn until_prefix(state: &str) -> &'static str {
    match state {
        "arming" => "Exit delay ",
        "pending" => "Entry delay ",
        "triggered" => "Siren ",
        _ => "",
    }
}

fn clock(ts: Timestamp, tz: &TimeZone) -> String {
    ts.to_zoned(tz.clone()).strftime("%-I:%M:%S %p").to_string()
}

/// "Armed away since 10:02 PM". Older changes also get the date, so a stale state is obvious.
fn since_text(since: Timestamp, now: Timestamp, tz: &TimeZone) -> String {
    let then = since.to_zoned(tz.clone());
    let time = then.strftime("%-I:%M %p").to_string();
    if then.date() == now.to_zoned(tz.clone()).date() {
        time
    } else {
        format!("{} {time}", then.strftime("%b %-d"))
    }
}

/// The status page line, for example "Armed away since 10:02 PM". `None` without a panel.
pub(super) fn status_line(states: &[Arc<EntityState>], tz: &TimeZone) -> Option<String> {
    status_line_at(states, tz, Timestamp::now())
}

fn status_line_at(states: &[Arc<EntityState>], tz: &TimeZone, now: Timestamp) -> Option<String> {
    let p = panel(states)?;
    Some(format!(
        "{} since {}",
        headline(&p),
        since_text(p.last_changed, now, tz)
    ))
}

/// A mode's button text: "Arm home".
fn mode_label(mode: &str) -> String {
    format!("Arm {mode}")
}

/// Everything the template needs. A pure function: the caller passes the states, the time zone
/// and an optional error to show.
pub(super) fn view(states: &[Arc<EntityState>], tz: &TimeZone, error: Option<&str>) -> Value {
    let Some(p) = panel(states) else {
        return json!({ "panel": null, "error": error });
    };
    let state = p.state.as_str();
    let until = text_attr(&p, "until")
        .and_then(|t| t.parse::<Timestamp>().ok())
        .map(|t| format!("{}until {}", until_prefix(state), clock(t, tz)));
    let switch = text_attr(&p, "auto_arm_switch")
        .and_then(|id| states.iter().find(|s| s.entity_id.as_str() == id))
        .map(|s| json!({ "on": s.state == "on", "known": s.state == "on" || s.state == "off" }));
    let modes: Vec<Value> = list_attr(&p, "modes")
        .into_iter()
        .map(|m| json!({ "mode": m, "label": mode_label(&m) }))
        .collect();
    let refresh = matches!(state, "arming" | "pending" | "triggered");
    json!({
        "panel": {
            "id": p.entity_id.as_str(),
            "state": state,
            "headline": headline(&p),
            "tone": tone(state),
            "disarmed": state == "disarmed",
            "until": until,
            "changed_by": text_attr(&p, "changed_by"),
            "triggered_by": text_attr(&p, "triggered_by_name"),
            "open": list_attr(&p, "open_sensors"),
            "bypassed": list_attr(&p, "bypassed"),
            "unavailable": list_attr(&p, "unavailable_sensors"),
            "failure": text_attr(&p, "last_arm_failure"),
            "modes": modes,
            "force": text_attr(&p, "open_sensor_policy") == Some("refuse"),
            "switch": switch,
        },
        "refresh": refresh,
        "error": error,
    })
}

fn alarm_page(
    state: &ApiState,
    session: &Session,
    status: StatusCode,
    error: Option<&str>,
) -> Response {
    let ctx = view(&state.hub.states().all(), &TimeZone::system(), error);
    render(state, "alarm.html", status, session, ctx)
}

/// The alarm page.
pub(super) async fn page(
    State(state): State<ApiState>,
    Extension(session): Extension<Session>,
) -> Response {
    alarm_page(&state, &session, StatusCode::OK, None)
}

/// Runs the call. Success goes back to the page (303); a refusal shows on the page itself, a
/// `BadData` refusal (mapped to `BadRequest`) as 422.
async fn act(state: &ApiState, session: &Session, call: ActionCall) -> Response {
    match state.hub.call(call).await {
        Ok(_) => Redirect::to("/ui/alarm").into_response(),
        Err(e) => {
            let status = match e {
                HubError::BadRequest(_) => StatusCode::UNPROCESSABLE_ENTITY,
                _ => hub_error_status(&e),
            };
            alarm_page(state, session, status, Some(&e.to_string()))
        }
    }
}

fn no_alarm(state: &ApiState, session: &Session) -> Response {
    error_page(
        state,
        session,
        StatusCode::NOT_FOUND,
        "No alarm configured.",
    )
}

/// `POST /ui/alarm/arm`: fields `mode`, `force`, `csrf`.
pub(super) async fn arm(
    State(state): State<ApiState>,
    Extension(session): Extension<Session>,
    Form(form): Form<HashMap<String, String>>,
) -> Response {
    if !csrf_ok(&session, &form) {
        return forbidden();
    }
    let Some(p) = panel(&state.hub.states().all()) else {
        return no_alarm(&state, &session);
    };
    let mode = form.get("mode").map_or("", String::as_str);
    if !matches!(mode, "home" | "away" | "night") {
        return error_page(
            &state,
            &session,
            StatusCode::BAD_REQUEST,
            "Unknown alarm mode.",
        );
    }
    let force = matches!(
        form.get("force").map(String::as_str),
        Some("on" | "1" | "true")
    );
    let call = ActionCall {
        domain: "alarm_control_panel".into(),
        name: format!("alarm_arm_{mode}"),
        target: vec![p.entity_id.clone()],
        data: json!({ "force": force, "changed_by": CHANGED_BY }),
    };
    act(&state, &session, call).await
}

/// `POST /ui/alarm/disarm`: field `csrf`.
pub(super) async fn disarm(
    State(state): State<ApiState>,
    Extension(session): Extension<Session>,
    Form(form): Form<HashMap<String, String>>,
) -> Response {
    if !csrf_ok(&session, &form) {
        return forbidden();
    }
    let Some(p) = panel(&state.hub.states().all()) else {
        return no_alarm(&state, &session);
    };
    let call = ActionCall {
        domain: "alarm_control_panel".into(),
        name: "alarm_disarm".into(),
        target: vec![p.entity_id.clone()],
        data: json!({ "changed_by": CHANGED_BY }),
    };
    act(&state, &session, call).await
}

/// `POST /ui/alarm/auto_arm`: fields `on` (`1` or `0`) and `csrf`.
pub(super) async fn auto_arm(
    State(state): State<ApiState>,
    Extension(session): Extension<Session>,
    Form(form): Form<HashMap<String, String>>,
) -> Response {
    if !csrf_ok(&session, &form) {
        return forbidden();
    }
    let Some(p) = panel(&state.hub.states().all()) else {
        return no_alarm(&state, &session);
    };
    let name = match form.get("on").map(String::as_str) {
        Some("1") => "turn_on",
        Some("0") => "turn_off",
        _ => {
            return error_page(
                &state,
                &session,
                StatusCode::BAD_REQUEST,
                "Choose on or off.",
            );
        }
    };
    let Some(switch) = text_attr(&p, "auto_arm_switch").and_then(|id| EntityId::new(id).ok())
    else {
        return error_page(
            &state,
            &session,
            StatusCode::NOT_FOUND,
            "The alarm has no auto-arm switch.",
        );
    };
    // The switch actions take no data (section 5.9).
    let call = ActionCall {
        domain: "switch".into(),
        name: name.into(),
        target: vec![switch],
        data: json!({}),
    };
    act(&state, &session, call).await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn la() -> TimeZone {
        TimeZone::get("America/Los_Angeles").unwrap()
    }

    fn st(id: &str, value: &str, attrs: Value, changed: &str) -> Arc<EntityState> {
        let t: Timestamp = changed.parse().unwrap();
        let Value::Object(attributes) = attrs else {
            panic!("an object");
        };
        Arc::new(EntityState {
            entity_id: EntityId::new(id).unwrap(),
            state: value.into(),
            attributes,
            last_changed: t,
            last_updated: t,
        })
    }

    #[test]
    fn the_until_time_is_in_the_given_zone() {
        // 2026-11-12 06:02:31 UTC is 10:02:31 PM on 11 November in Los Angeles (UTC-8).
        let p = st(
            "alarm_control_panel.security",
            "armed_away",
            json!({"mode": "away", "until": "2026-11-12T06:02:31Z"}),
            "2026-11-12T06:02:00Z",
        );
        let v = view(&[p], &la(), None);
        assert_eq!(v["panel"]["until"], "until 10:02:31 PM");
        assert_eq!(v["panel"]["headline"], "Armed away");
    }

    #[test]
    fn the_status_line_names_the_time_in_the_given_zone() {
        let p = st(
            "alarm_control_panel.security",
            "armed_away",
            json!({"mode": "away"}),
            "2026-11-12T06:02:00Z",
        );
        let now: Timestamp = "2026-11-12T07:00:00Z".parse().unwrap();
        assert_eq!(
            status_line_at(std::slice::from_ref(&p), &la(), now).as_deref(),
            Some("Armed away since 10:02 PM")
        );
        let later: Timestamp = "2026-11-14T07:00:00Z".parse().unwrap();
        assert_eq!(
            status_line_at(&[p], &la(), later).as_deref(),
            Some("Armed away since Nov 11 10:02 PM")
        );
        assert_eq!(status_line_at(&[], &la(), now), None);
    }

    #[test]
    fn only_a_quiet_panel_stays_without_refresh() {
        let mk = |s: &str| {
            st(
                "alarm_control_panel.security",
                s,
                json!({}),
                "2026-11-12T06:02:00Z",
            )
        };
        for (s, want) in [
            ("disarmed", false),
            ("armed_home", false),
            ("arming", true),
            ("pending", true),
            ("triggered", true),
        ] {
            assert_eq!(view(&[mk(s)], &la(), None)["refresh"], want, "{s}");
        }
    }
}
