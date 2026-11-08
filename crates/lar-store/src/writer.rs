//! The writer thread. Stub: card E1 implements it.

use std::sync::Arc;

use lar_plugin_api::State;

use crate::{Store, StoreError};

/// Owns the writer thread. Writes queue in order and never block the caller.
pub struct StoreHandle {
    _private: (),
}

impl StoreHandle {
    /// Starts the writer thread around `store`.
    pub fn spawn(_store: Box<dyn Store>) -> Self {
        todo!("card E1")
    }

    /// Queues a state write.
    pub fn put_state(&self, _state: Arc<State>) {
        todo!("card E1")
    }

    /// Queues a key/value write.
    pub fn put_kv(&self, _key: String, _value: Vec<u8>) {
        todo!("card E1")
    }

    /// Reads a key/value pair, after every write queued before it.
    pub async fn get_kv(&self, _key: String) -> Result<Option<Vec<u8>>, StoreError> {
        todo!("card E1")
    }

    /// Drains the queue, then closes the store.
    pub async fn close(self) -> Result<(), StoreError> {
        todo!("card E1")
    }
}
