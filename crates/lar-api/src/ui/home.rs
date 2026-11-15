//! The home page at `/ui/` (UX plan, card HM): what is happening in the house right now.
//!
//! Top to bottom: problems, the alarm, who is home, and the next automations. Each of those four
//! is a live region (D118). The long tables moved to the System page.

use std::sync::Arc;

use axum::Extension;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::Response;
use jiff::tz::TimeZone;
use jiff::{SignedDuration, Timestamp};
use lar_plugin_api::{AutomationInfo, Health, State as EntityState};
use serde_json::{Value, json};

use super::{alarm, history, local, page, presence, utc};
use crate::ApiState;
use crate::auth::Session;
use crate::hub::PluginInfo;

/// A failed run counts as a problem for this long after it finished.
const FAILURE_WINDOW: SignedDuration = SignedDuration::from_hours(24);

/// How many upcoming automation fires the page lists.
const COMING_UP: usize = 3;

pub(super) async fn render(
    State(state): State<ApiState>,
    Extension(session): Extension<Session>,
) -> Response {
    let write_errors = match state.hub.history() {
        Some(h) => {
            let status = history::status_json(h.as_ref(), &TimeZone::system()).await;
            status.get("write_errors").and_then(Value::as_u64)
        }
        None => None,
    };
    let ctx = view(
        &state.hub.plugins(),
        &state.hub.automations(),
        &state.hub.states().all(),
        write_errors,
        &TimeZone::system(),
        Timestamp::now(),
    );
    page(&state, "home.html", StatusCode::OK, &session, ctx)
}

fn problem(text: String, href: String) -> Value {
    json!({ "text": text, "href": href })
}

fn why(reason: &str) -> String {
    if reason.is_empty() {
        String::new()
    } else {
        format!(": {reason}")
    }
}

/// The problem lines, in the order the plan fixes: plugins, automations, alarm sensors, history.
fn problems(
    plugins: &[PluginInfo],
    automations: &[AutomationInfo],
    alarm_panel: &Value,
    write_errors: Option<u64>,
    now: Timestamp,
) -> Vec<Value> {
    let mut out = Vec::new();
    let unavailable: Vec<&str> = alarm_panel["unavailable"]
        .as_array()
        .map(|l| l.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    for p in plugins {
        let (word, reason) = match &p.health {
            Some(Health::Down(r)) => ("down", r),
            // The alarm is degraded by its quiet sensors, which get their own clearer line below.
            Some(Health::Degraded(_)) if p.domain == "alarm" && !unavailable.is_empty() => continue,
            Some(Health::Degraded(r)) => ("degraded", r),
            _ => continue,
        };
        out.push(problem(
            format!("Plugin {} is {word}{}", p.domain, why(reason)),
            format!("/ui/plugins/{}", super::urlencode(&p.domain)),
        ));
    }
    for a in automations {
        let Some(last) = a.last_run.as_ref().filter(|l| l.outcome.is_failure()) else {
            continue;
        };
        if now.duration_since(last.finished) > FAILURE_WINDOW {
            continue;
        }
        let (label, reason) = super::outcome_parts(&last.outcome);
        let title = a.alias.as_deref().unwrap_or(&a.id);
        out.push(problem(
            format!("Automation {title} {label}{}", why(reason)),
            format!("/ui/automations/{}", super::urlencode(&a.id)),
        ));
    }
    if !unavailable.is_empty() {
        out.push(problem(
            format!("Alarm sensors not reporting: {}", unavailable.join(", ")),
            "/ui/alarm".into(),
        ));
    }
    if let Some(n) = write_errors.filter(|n| *n > 0) {
        let noun = if n == 1 { "error" } else { "errors" };
        out.push(problem(
            format!("History has {n} write {noun}"),
            "/ui/system".into(),
        ));
    }
    out
}

/// The next fires, soonest first.
fn coming_up(automations: &[AutomationInfo]) -> Vec<Value> {
    let mut next: Vec<(Timestamp, &AutomationInfo)> = automations
        .iter()
        .filter_map(|a| a.next_fire.map(|t| (t, a)))
        .collect();
    next.sort_by_key(|(t, _)| *t);
    next.into_iter()
        .take(COMING_UP)
        .map(|(t, a)| {
            json!({
                "href": format!("/ui/automations/{}", super::urlencode(&a.id)),
                "title": a.alias.as_deref().unwrap_or(&a.id),
                "at": local(t),
                "at_utc": utc(t),
            })
        })
        .collect()
}

/// Everything the template needs. A pure function: the caller passes what the hub knows, the
/// history's write-error count (if there is a history), the time zone and the time.
pub(super) fn view(
    plugins: &[PluginInfo],
    automations: &[AutomationInfo],
    states: &[Arc<EntityState>],
    write_errors: Option<u64>,
    tz: &TimeZone,
    now: Timestamp,
) -> Value {
    let alarm_view = alarm::view(states, tz, None);
    let panel = &alarm_view["panel"];
    let alarm = if panel.is_null() {
        Value::Null
    } else {
        json!({
            "line": alarm::status_line(states, tz),
            "tone": panel["tone"],
            "disarmed": panel["disarmed"],
            "switch": panel["switch"],
        })
    };
    // The reply is only for the device table, which this page does not show.
    let people = presence::view(states, Err(String::new()), tz, now)["people"].clone();
    json!({
        "problems": problems(plugins, automations, panel, write_errors, now),
        "alarm": alarm,
        "people": people,
        "coming_up": coming_up(automations),
    })
}
