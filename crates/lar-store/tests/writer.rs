#![cfg(all(feature = "sqlite", feature = "conformance"))]

use std::sync::{Arc, Mutex};

use lar_plugin_api::{Attributes, EntityId, State};
use lar_store::sqlite::SqliteStore;
use lar_store::{Store, StoreError, StoreHandle};

fn state(id: &str, value: &str) -> Arc<State> {
    let ts: jiff::Timestamp = "2026-11-07T20:00:00Z".parse().expect("timestamp");
    Arc::new(State {
        entity_id: EntityId::new(id).expect("id"),
        state: value.to_string(),
        attributes: Attributes::new(),
        last_changed: ts,
        last_updated: ts,
    })
}

/// Records every call; `put_state` fails for `bad.id`.
#[derive(Clone, Default)]
struct Fake {
    log: Arc<Mutex<Vec<String>>>,
    kv: Arc<Mutex<std::collections::HashMap<String, Vec<u8>>>>,
}

impl Store for Fake {
    fn load_states(&mut self) -> Result<Vec<State>, StoreError> {
        Ok(Vec::new())
    }
    fn put_state(&mut self, s: &State) -> Result<(), StoreError> {
        if s.entity_id.to_string() == "sensor.bad" {
            return Err(StoreError::Backend("injected".into()));
        }
        self.log
            .lock()
            .unwrap()
            .push(format!("{}={}", s.entity_id, s.state));
        Ok(())
    }
    fn delete_state(&mut self, _id: &EntityId) -> Result<(), StoreError> {
        Ok(())
    }
    fn get_kv(&mut self, key: &str) -> Result<Option<Vec<u8>>, StoreError> {
        Ok(self.kv.lock().unwrap().get(key).cloned())
    }
    fn put_kv(&mut self, key: &str, value: &[u8]) -> Result<(), StoreError> {
        self.kv.lock().unwrap().insert(key.into(), value.to_vec());
        Ok(())
    }
}

#[tokio::test]
async fn writes_apply_in_order_and_close_drains() {
    let fake = Fake::default();
    let log = fake.log.clone();
    let h = StoreHandle::spawn(Box::new(fake));
    for i in 0..200 {
        h.put_state(state("sensor.a", &i.to_string()));
    }
    h.close().await.expect("close");
    let log = log.lock().unwrap();
    assert_eq!(log.len(), 200);
    for (i, line) in log.iter().enumerate() {
        assert_eq!(line, &format!("sensor.a={i}"));
    }
}

#[tokio::test]
async fn get_kv_sees_earlier_writes() {
    let h = StoreHandle::spawn(Box::new(Fake::default()));
    h.put_kv("k".into(), b"v".to_vec());
    assert_eq!(h.get_kv("k".into()).await.unwrap(), Some(b"v".to_vec()));
    assert_eq!(h.get_kv("nope".into()).await.unwrap(), None);
    h.close().await.unwrap();
}

#[tokio::test]
async fn write_error_is_counted_and_thread_keeps_running() {
    let fake = Fake::default();
    let log = fake.log.clone();
    let h = StoreHandle::spawn(Box::new(fake));
    h.put_state(state("sensor.ok", "1"));
    h.put_state(state("sensor.bad", "x"));
    h.put_state(state("sensor.ok", "2"));
    // A read round-trips through the thread, so all three writes are done after it.
    h.get_kv("sync".into()).await.unwrap();
    assert_eq!(h.write_errors(), 1);
    assert_eq!(
        *log.lock().unwrap(),
        vec!["sensor.ok=1".to_string(), "sensor.ok=2".to_string()]
    );
    h.close().await.unwrap();
}

#[test]
fn dropping_without_close_still_drains() {
    let fake = Fake::default();
    let log = fake.log.clone();
    let h = StoreHandle::spawn(Box::new(fake));
    for i in 0..50 {
        h.put_state(state("sensor.a", &i.to_string()));
    }
    drop(h);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while log.lock().unwrap().len() < 50 && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert_eq!(log.lock().unwrap().len(), 50);
}

#[tokio::test]
async fn thousand_queued_writes_through_sqlite_last_wins() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("w.db");
    let h = StoreHandle::spawn(Box::new(SqliteStore::open(&path).unwrap()));
    for i in 0..1000 {
        h.put_state(state("sensor.a", &i.to_string()));
    }
    h.put_kv("k".into(), b"last".to_vec());
    h.get_kv("sync".into()).await.unwrap();
    assert_eq!(h.write_errors(), 0);
    h.close().await.unwrap();

    let mut s = SqliteStore::open(&path).unwrap();
    let states = s.load_states().unwrap();
    assert_eq!(states.len(), 1);
    assert_eq!(states[0].state, "999");
    assert_eq!(s.get_kv("k").unwrap(), Some(b"last".to_vec()));
}
