//! SQLite backend. Stub: card E1 implements it.

use std::path::Path;

use lar_plugin_api::{EntityId, State};

use crate::{Store, StoreError};

/// SQLite in WAL mode with `synchronous=FULL`.
pub struct SqliteStore {
    _private: (),
}

impl SqliteStore {
    /// Opens or creates the database at `path`.
    pub fn open(_path: &Path) -> Result<Self, StoreError> {
        todo!("card E1")
    }
}

impl Store for SqliteStore {
    fn load_states(&mut self) -> Result<Vec<State>, StoreError> {
        todo!("card E1")
    }

    fn put_state(&mut self, _state: &State) -> Result<(), StoreError> {
        todo!("card E1")
    }

    fn delete_state(&mut self, _id: &EntityId) -> Result<(), StoreError> {
        todo!("card E1")
    }

    fn get_kv(&mut self, _key: &str) -> Result<Option<Vec<u8>>, StoreError> {
        todo!("card E1")
    }

    fn put_kv(&mut self, _key: &str, _value: &[u8]) -> Result<(), StoreError> {
        todo!("card E1")
    }
}
