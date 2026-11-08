//! redb backend. Stub: card E2 implements it.

use std::path::Path;

use lar_plugin_api::{EntityId, State};

use crate::{Store, StoreError};

/// redb with immediate durability on every write.
pub struct RedbStore {
    _private: (),
}

impl RedbStore {
    /// Opens or creates the database at `path`.
    pub fn open(_path: &Path) -> Result<Self, StoreError> {
        todo!("card E2")
    }
}

impl Store for RedbStore {
    fn load_states(&mut self) -> Result<Vec<State>, StoreError> {
        todo!("card E2")
    }

    fn put_state(&mut self, _state: &State) -> Result<(), StoreError> {
        todo!("card E2")
    }

    fn delete_state(&mut self, _id: &EntityId) -> Result<(), StoreError> {
        todo!("card E2")
    }

    fn get_kv(&mut self, _key: &str) -> Result<Option<Vec<u8>>, StoreError> {
        todo!("card E2")
    }

    fn put_kv(&mut self, _key: &str, _value: &[u8]) -> Result<(), StoreError> {
        todo!("card E2")
    }
}
