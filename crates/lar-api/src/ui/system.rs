//! The System page at `/ui/system`: plugin health, automations, the grouped entity list and the
//! history file's statistics. `?q=` filters the entity list by name or id.

use std::collections::HashMap;

use axum::Extension;
use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::response::Response;
use serde_json::{Value, json};

use super::{automation_json, entity_row, history, page, percent_encode, plugin_json};
use crate::ApiState;
use crate::auth::Session;

/// The group for entities that no plugin owns (D116).
const OTHER: &str = "Other";

/// Groups every entity by its owner plugin (plugin order, "Other" last), sorted by name within a
/// group, keeping only entities whose name or id contains `filter` (case-insensitive).
fn entity_groups(state: &ApiState, filter: &str) -> Vec<Value> {
    let needle = filter.trim().to_lowercase();
    let plugins = state.hub.plugins();
    // Each entity belongs to the first plugin that lists it, as `entity_owner` does.
    let mut owner_of: HashMap<&str, usize> = HashMap::new();
    for (i, p) in plugins.iter().enumerate() {
        for id in &p.entities {
            owner_of.entry(id.as_str()).or_insert(i);
        }
    }
    // One bucket per plugin, then the "Other" bucket.
    let mut buckets: Vec<Vec<Value>> = vec![Vec::new(); plugins.len() + 1];
    for s in state.hub.states().all() {
        let row = entity_row(state, &s);
        let name = row["name"].as_str().unwrap_or_default().to_lowercase();
        let id = s.entity_id.as_str().to_lowercase();
        if !needle.is_empty() && !name.contains(&needle) && !id.contains(&needle) {
            continue;
        }
        let bucket = owner_of
            .get(s.entity_id.as_str())
            .copied()
            .unwrap_or(plugins.len());
        buckets[bucket].push(row);
    }
    let names = plugins
        .iter()
        .map(|p| p.domain.as_str())
        .chain(std::iter::once(OTHER));
    names
        .zip(buckets)
        .filter(|(_, rows)| !rows.is_empty())
        .map(|(name, mut rows)| {
            rows.sort_by_cached_key(|r| {
                (
                    r["name"].as_str().unwrap_or_default().to_lowercase(),
                    r["id"].as_str().unwrap_or_default().to_owned(),
                )
            });
            json!({ "name": name, "count": rows.len(), "entities": rows })
        })
        .collect()
}

/// The page's own path and query, for the toggle forms' `next` field. It is safe in an attribute
/// and in a URL: the path, then the percent-encoded filter (§5.4).
fn next_url(q: &str) -> String {
    if q.is_empty() {
        "/ui/system".to_owned()
    } else {
        format!("/ui/system?q={}", percent_encode(q))
    }
}

pub(super) async fn render(
    State(state): State<ApiState>,
    Extension(session): Extension<Session>,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    let q = query.get("q").cloned().unwrap_or_default();
    let plugins: Vec<Value> = state.hub.plugins().iter().map(plugin_json).collect();
    let automations: Vec<Value> = state
        .hub
        .automations()
        .iter()
        .map(automation_json)
        .collect();
    let groups = entity_groups(&state, &q);
    let next = next_url(&q);
    let history = match state.hub.history() {
        Some(h) => Some(history::status_json(h.as_ref(), &jiff::tz::TimeZone::system()).await),
        None => None,
    };
    page(
        &state,
        "system.html",
        StatusCode::OK,
        &session,
        json!({
            "plugins": plugins,
            "automations": automations,
            "groups": groups,
            "q": q,
            "next": next,
            "history": history,
        }),
    )
}

#[cfg(test)]
mod tests {
    use super::next_url;

    #[test]
    fn next_is_the_path_with_the_encoded_filter() {
        assert_eq!(next_url(""), "/ui/system");
        assert_eq!(next_url("lamp"), "/ui/system?q=lamp");
        assert_eq!(
            next_url("a b&c=\"<>#"),
            "/ui/system?q=a%20b%26c%3D%22%3C%3E%23"
        );
    }
}
