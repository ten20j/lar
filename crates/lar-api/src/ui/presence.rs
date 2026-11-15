//! `/ui/presence`: who is home (Phase 4 plan section 5.10).
//!
//! The page reads the tracker entities from the state store and asks the Deco plugin for its
//! client list. A failed call never hides the people: it only adds a notice.

use std::sync::Arc;

use axum::Extension;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::Response;
use jiff::Timestamp;
use jiff::tz::TimeZone;
use lar_plugin_api::{ActionCall, State as EntityState};
use serde_json::{Value, json};

use super::page as render;
use crate::ApiState;
use crate::auth::Session;

/// The "who's home" page.
pub(super) async fn page(
    State(state): State<ApiState>,
    Extension(session): Extension<Session>,
) -> Response {
    let states = state.hub.states().all();
    let call = ActionCall {
        domain: "deco".into(),
        name: "clients".into(),
        target: Vec::new(),
        data: json!({}),
    };
    let reply = state.hub.call(call).await.map_err(|e| e.to_string());
    let ctx = view(&states, reply, &TimeZone::system(), Timestamp::now());
    render(&state, "presence.html", StatusCode::OK, &session, ctx)
}

/// A tracker's display name: its `friendly_name`, else the part of the id after the dot.
fn tracker_name(s: &EntityState) -> String {
    s.attributes
        .get("friendly_name")
        .and_then(Value::as_str)
        .map_or_else(
            || {
                let id = s.entity_id.as_str();
                id.split_once('.').map_or(id, |(_, rest)| rest).to_owned()
            },
            str::to_owned,
        )
}

fn attr<'a>(s: &'a EntityState, key: &str) -> Option<&'a str> {
    s.attributes
        .get(key)
        .and_then(Value::as_str)
        .filter(|v| !v.is_empty())
}

/// "Away since 14:32", or "Away since yesterday 22:10", or a full date for older times.
/// Uses the time zone given, so tests do not depend on the machine's zone.
pub(super) fn away_text(since: Timestamp, now: Timestamp, tz: &TimeZone) -> String {
    let then = since.to_zoned(tz.clone());
    let today = now.to_zoned(tz.clone()).date();
    let clock = then.strftime("%H:%M").to_string();
    if then.date() == today {
        format!("Away since {clock}")
    } else if today.yesterday().is_ok_and(|y| y == then.date()) {
        format!("Away since yesterday {clock}")
    } else {
        format!("Away since {} {clock}", then.strftime("%Y-%m-%d"))
    }
}

/// One person's row.
fn person_json(s: &EntityState, now: Timestamp, tz: &TimeZone) -> Value {
    let (class, text) = match s.state.as_str() {
        "home" => {
            let place: Vec<&str> = [attr(s, "deco"), attr(s, "connection")]
                .into_iter()
                .flatten()
                .collect();
            let text = if place.is_empty() {
                "Home".to_owned()
            } else {
                format!("Home on {}", place.join(" · "))
            };
            ("ok", text)
        }
        "not_home" => {
            let since = attr(s, "away_since").and_then(|t| t.parse::<Timestamp>().ok());
            let text = since.map_or_else(|| "Away".to_owned(), |t| away_text(t, now, tz));
            ("", text)
        }
        "unavailable" => ("bad", "Unavailable".to_owned()),
        _ => ("muted", "Unknown".to_owned()),
    };
    json!({
        "name": tracker_name(s),
        "entity": s.entity_id.as_str(),
        "class": class,
        "text": text,
    })
}

fn str_of(v: &Value, key: &str) -> String {
    v.get(key).and_then(Value::as_str).unwrap_or("").to_owned()
}

/// Turns the `deco.clients` answer into one table per unit. Clients keep the order they came in
/// (the plugin sorts them); units keep their order too, and any client whose unit is not listed
/// gets a table of its own (offline clients have no unit: "Not connected").
fn devices_json(reply: &Value) -> Value {
    let clients = reply
        .get("clients")
        .and_then(Value::as_array)
        .map_or(&[][..], Vec::as_slice);
    let row = |c: &Value| {
        json!({
            "name": str_of(c, "name"),
            "ip": str_of(c, "ip"),
            "mac": str_of(c, "mac"),
            "connection": str_of(c, "connection"),
            "person": c.get("person").and_then(Value::as_str),
            "online": c.get("online").and_then(Value::as_bool).unwrap_or(true),
        })
    };
    let mut groups: Vec<(String, Value, Vec<Value>)> = reply
        .get("units")
        .and_then(Value::as_array)
        .map_or(&[][..], Vec::as_slice)
        .iter()
        .map(|u| {
            let info = json!({
                "name": str_of(u, "name"),
                "model": str_of(u, "model"),
                "ip": str_of(u, "ip"),
            });
            (str_of(u, "name"), info, Vec::new())
        })
        .collect();
    for c in clients {
        let unit = str_of(c, "unit");
        let at = groups.iter().position(|(n, _, _)| *n == unit);
        let at = at.unwrap_or_else(|| {
            let name = if unit.is_empty() {
                "Not connected"
            } else {
                &unit
            };
            let info = json!({ "name": name, "model": "", "ip": "" });
            groups.push((unit.clone(), info, Vec::new()));
            groups.len() - 1
        });
        groups[at].2.push(row(c));
    }
    let tables: Vec<Value> = groups
        .into_iter()
        .map(|(_, mut info, rows)| {
            info["clients"] = Value::Array(rows);
            info
        })
        .collect();
    // The real Deco also lists every remembered offline device, so count the online ones.
    let online = clients
        .iter()
        .filter(|c| c.get("online").and_then(Value::as_bool).unwrap_or(true))
        .count();
    json!({ "count": online, "units": tables })
}

/// Everything the template needs. A pure function: the caller passes the states, the answer of
/// `deco.clients`, the time zone and the time.
pub(super) fn view(
    states: &[Arc<EntityState>],
    reply: Result<Value, String>,
    tz: &TimeZone,
    now: Timestamp,
) -> Value {
    let mut people: Vec<Value> = states
        .iter()
        .filter(|s| s.entity_id.as_str().starts_with("device_tracker."))
        .map(|s| person_json(s, now, tz))
        .collect();
    people.sort_by_cached_key(|p| str_of(p, "name").to_lowercase());
    let adult = states
        .iter()
        .find(|s| s.entity_id.as_str() == "binary_sensor.adult_home")
        .map(|s| match s.state.as_str() {
            "on" => "yes",
            "off" => "no",
            _ => "unknown",
        });
    let (devices, error) = match reply {
        Ok(v) if v.get("clients").is_some() => (Some(devices_json(&v)), None),
        Ok(_) => (
            None,
            Some("The Deco plugin gave an answer Lar cannot read.".to_owned()),
        ),
        Err(e) => (None, Some(e)),
    };
    json!({
        "people": people,
        "adult_home": adult,
        "devices": devices,
        "error": error,
    })
}

/// The status page line: the names of the people at home, "nobody", or "unknown" when no tracker
/// has a known state. `None` when nobody is tracked at all.
pub(super) fn home_line(states: &[Arc<EntityState>]) -> Option<String> {
    let trackers: Vec<&Arc<EntityState>> = states
        .iter()
        .filter(|s| s.entity_id.as_str().starts_with("device_tracker."))
        .collect();
    if trackers.is_empty() {
        return None;
    }
    let mut home: Vec<String> = trackers
        .iter()
        .filter(|s| s.state == "home")
        .map(|s| tracker_name(s))
        .collect();
    home.sort_by_key(|n| n.to_lowercase());
    if !home.is_empty() {
        return Some(home.join(", "));
    }
    let known = trackers.iter().any(|s| s.state == "not_home");
    Some(if known { "nobody" } else { "unknown" }.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn la() -> TimeZone {
        TimeZone::get("America/Los_Angeles").unwrap()
    }

    fn ts(s: &str) -> Timestamp {
        s.parse().unwrap()
    }

    #[test]
    fn away_today_yesterday_and_older_in_the_given_zone() {
        // 2026-11-11 22:40 UTC is 14:40 in Los Angeles (UTC-8 after the 1 November change).
        let now = ts("2026-11-11T22:40:00Z");
        assert_eq!(
            away_text(ts("2026-11-11T22:32:00Z"), now, &la()),
            "Away since 14:32"
        );
        assert_eq!(
            away_text(ts("2026-11-11T06:10:00Z"), now, &la()),
            "Away since yesterday 22:10"
        );
        assert_eq!(
            away_text(ts("2026-11-08T06:10:00Z"), now, &la()),
            "Away since 2026-11-07 22:10"
        );
    }

    #[test]
    fn the_same_instant_is_a_different_day_in_utc() {
        let now = ts("2026-11-11T22:40:00Z");
        assert_eq!(
            away_text(ts("2026-11-11T06:10:00Z"), now, &TimeZone::UTC),
            "Away since 06:10"
        );
    }
}
