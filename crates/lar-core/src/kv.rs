//! Durable key-value storage, as core sees it.

use std::collections::BTreeMap;
use std::sync::{Mutex, PoisonError};

use lar_plugin_api::BoxFuture;

/// A key-value operation failed.
#[derive(Debug, Clone, thiserror::Error)]
#[error("{0}")]
pub struct KvError(pub String);

/// Durable key-value storage. In the binary it's backed by lar-store's `kv` table.
pub trait Kv: Send + Sync + 'static {
    /// Reads `key`, after every write queued before it.
    fn get(&self, key: &str) -> BoxFuture<'static, Result<Option<Vec<u8>>, KvError>>;
    /// Queues a write; durable within a moment.
    fn put(&self, key: &str, value: Vec<u8>);
}

/// An in-memory [`Kv`], for tests.
#[derive(Default)]
pub struct MemoryKv {
    map: Mutex<BTreeMap<String, Vec<u8>>>,
}

impl MemoryKv {
    /// A copy of everything stored so far.
    pub fn snapshot(&self) -> BTreeMap<String, Vec<u8>> {
        self.map
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

impl Kv for MemoryKv {
    fn get(&self, key: &str) -> BoxFuture<'static, Result<Option<Vec<u8>>, KvError>> {
        let value = self
            .map
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(key)
            .cloned();
        Box::pin(async move { Ok(value) })
    }

    fn put(&self, key: &str, value: Vec<u8>) {
        self.map
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(key.to_string(), value);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn memory_kv_round_trip() {
        let kv = MemoryKv::default();
        assert_eq!(kv.get("a").await.unwrap(), None);
        kv.put("a", b"1".to_vec());
        kv.put("a", b"2".to_vec());
        kv.put("b", b"3".to_vec());
        assert_eq!(kv.get("a").await.unwrap(), Some(b"2".to_vec()));
        let snap = kv.snapshot();
        assert_eq!(snap.len(), 2);
        assert_eq!(snap["b"], b"3".to_vec());
    }
}
