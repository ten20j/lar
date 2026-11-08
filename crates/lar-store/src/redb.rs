//! redb backend: two tables, each write its own transaction committed with
//! `Durability::Immediate` (redb's default, set explicitly so it can't drift).

use std::path::Path;

use lar_plugin_api::{EntityId, State};
use redb::{Database, Durability, ReadableDatabase, ReadableTable, TableDefinition};

use crate::{Store, StoreError};

const STATES: TableDefinition<&str, &[u8]> = TableDefinition::new("states");
const KV: TableDefinition<&str, &[u8]> = TableDefinition::new("kv");

/// redb with immediate durability on every write.
pub struct RedbStore {
    db: Database,
}

fn backend<E: std::fmt::Display>(e: E) -> StoreError {
    StoreError::Backend(e.to_string())
}

impl RedbStore {
    /// Opens or creates the database at `path`.
    pub fn open(path: &Path) -> Result<Self, StoreError> {
        let db = Database::create(path).map_err(backend)?;
        let txn = db.begin_write().map_err(backend)?;
        txn.open_table(STATES).map_err(backend)?;
        txn.open_table(KV).map_err(backend)?;
        txn.commit().map_err(backend)?;
        Ok(Self { db })
    }

    /// Runs `f` in its own write transaction and commits it durably.
    fn write<F>(&self, f: F) -> Result<(), StoreError>
    where
        F: FnOnce(&redb::WriteTransaction) -> Result<(), StoreError>,
    {
        let mut txn = self.db.begin_write().map_err(backend)?;
        txn.set_durability(Durability::Immediate).map_err(backend)?;
        f(&txn)?;
        txn.commit().map_err(backend)
    }
}

impl Store for RedbStore {
    fn load_states(&mut self) -> Result<Vec<State>, StoreError> {
        let txn = self.db.begin_read().map_err(backend)?;
        let table = txn.open_table(STATES).map_err(backend)?;
        let mut out = Vec::new();
        for row in table.iter().map_err(backend)? {
            let (id, json) = row.map_err(backend)?;
            let state: State = serde_json::from_slice(json.value())
                .map_err(|e| StoreError::Corrupt(format!("state {}: {e}", id.value())))?;
            out.push(state);
        }
        Ok(out)
    }

    fn put_state(&mut self, state: &State) -> Result<(), StoreError> {
        let json = serde_json::to_vec(state)
            .map_err(|e| StoreError::Backend(format!("encode state: {e}")))?;
        let id = state.entity_id.to_string();
        self.write(|txn| {
            let mut table = txn.open_table(STATES).map_err(backend)?;
            table
                .insert(id.as_str(), json.as_slice())
                .map_err(backend)?;
            Ok(())
        })
    }

    fn delete_state(&mut self, id: &EntityId) -> Result<(), StoreError> {
        let id = id.to_string();
        self.write(|txn| {
            let mut table = txn.open_table(STATES).map_err(backend)?;
            table.remove(id.as_str()).map_err(backend)?;
            Ok(())
        })
    }

    fn get_kv(&mut self, key: &str) -> Result<Option<Vec<u8>>, StoreError> {
        let txn = self.db.begin_read().map_err(backend)?;
        let table = txn.open_table(KV).map_err(backend)?;
        let value = table.get(key).map_err(backend)?;
        Ok(value.map(|v| v.value().to_vec()))
    }

    fn put_kv(&mut self, key: &str, value: &[u8]) -> Result<(), StoreError> {
        self.write(|txn| {
            let mut table = txn.open_table(KV).map_err(backend)?;
            table.insert(key, value).map_err(backend)?;
            Ok(())
        })
    }
}
