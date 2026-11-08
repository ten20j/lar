//! A backend-independent test suite; each backend's tests call [`run_all`].

use std::path::Path;

use lar_plugin_api::{Attributes, EntityId, State};

use crate::Store;

type Open<'a> = &'a dyn Fn(&Path) -> Box<dyn Store>;

fn state(id: &str, value: &str) -> State {
    let ts: jiff::Timestamp = "2026-11-07T20:00:00Z".parse().expect("constant timestamp");
    let mut attributes = Attributes::new();
    attributes.insert("n".into(), serde_json::json!(value.len()));
    State {
        entity_id: EntityId::new(id).expect("test id is valid"),
        state: value.to_string(),
        attributes,
        last_changed: ts,
        last_updated: ts,
    }
}

fn sorted(mut v: Vec<State>) -> Vec<State> {
    v.sort_by(|a, b| a.entity_id.cmp(&b.entity_id));
    v
}

fn db_path(dir: &tempfile::TempDir) -> std::path::PathBuf {
    dir.path().join("store.db")
}

/// Runs all seven cases, each in its own temp dir.
pub fn run_all(open: Open<'_>) {
    empty_store_loads_empty(open);
    put_then_load(open);
    overwrite_keeps_one_row(open);
    delete_removes_state(open);
    kv_round_trip_and_missing_key(open);
    data_survives_drop_and_reopen(open);
    thousand_states_round_trip(open);
}

/// A fresh store has no states.
pub fn empty_store_loads_empty(open: Open<'_>) {
    let dir = tempfile::tempdir().expect("temp dir");
    let mut store = open(&db_path(&dir));
    assert!(store.load_states().expect("load").is_empty());
}

/// A state that was put comes back identical.
pub fn put_then_load(open: Open<'_>) {
    let dir = tempfile::tempdir().expect("temp dir");
    let mut store = open(&db_path(&dir));
    let s = state("sensor.a", "on");
    store.put_state(&s).expect("put");
    assert_eq!(store.load_states().expect("load"), vec![s]);
}

/// Putting the same entity twice leaves one row holding the latest value.
pub fn overwrite_keeps_one_row(open: Open<'_>) {
    let dir = tempfile::tempdir().expect("temp dir");
    let mut store = open(&db_path(&dir));
    store.put_state(&state("sensor.a", "one")).expect("put");
    let latest = state("sensor.a", "two");
    store.put_state(&latest).expect("put");
    assert_eq!(store.load_states().expect("load"), vec![latest]);
}

/// Deleting removes only that state, and deleting a missing one is fine.
pub fn delete_removes_state(open: Open<'_>) {
    let dir = tempfile::tempdir().expect("temp dir");
    let mut store = open(&db_path(&dir));
    let keep = state("sensor.keep", "k");
    let gone = state("sensor.gone", "g");
    store.put_state(&keep).expect("put");
    store.put_state(&gone).expect("put");
    store.delete_state(&gone.entity_id).expect("delete");
    store
        .delete_state(&gone.entity_id)
        .expect("delete a missing state");
    assert_eq!(store.load_states().expect("load"), vec![keep]);
}

/// Key/value pairs round trip, overwrite, and a missing key is None.
pub fn kv_round_trip_and_missing_key(open: Open<'_>) {
    let dir = tempfile::tempdir().expect("temp dir");
    let mut store = open(&db_path(&dir));
    assert_eq!(store.get_kv("missing").expect("get"), None);
    store.put_kv("k", b"v1").expect("put");
    assert_eq!(store.get_kv("k").expect("get"), Some(b"v1".to_vec()));
    store.put_kv("k", &[0, 255, 7]).expect("put");
    assert_eq!(store.get_kv("k").expect("get"), Some(vec![0, 255, 7]));
}

/// Data written before the store was dropped is there after reopening.
pub fn data_survives_drop_and_reopen(open: Open<'_>) {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = db_path(&dir);
    let s = state("sensor.a", "persist");
    {
        let mut store = open(&path);
        store.put_state(&s).expect("put");
        store.put_kv("k", b"v").expect("put");
    }
    let mut store = open(&path);
    assert_eq!(store.load_states().expect("load"), vec![s]);
    assert_eq!(store.get_kv("k").expect("get"), Some(b"v".to_vec()));
}

/// A thousand states all come back.
pub fn thousand_states_round_trip(open: Open<'_>) {
    let dir = tempfile::tempdir().expect("temp dir");
    let mut store = open(&db_path(&dir));
    let all: Vec<State> = (0..1000)
        .map(|i| state(&format!("sensor.s{i:04}"), &format!("value {i}")))
        .collect();
    for s in &all {
        store.put_state(s).expect("put");
    }
    assert_eq!(sorted(store.load_states().expect("load")), sorted(all));
}
