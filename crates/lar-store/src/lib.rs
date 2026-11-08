//! Lar's durable state store: SQLite or redb behind one synchronous trait.

#[cfg(feature = "conformance")]
pub mod conformance;
#[cfg(feature = "redb")]
pub mod redb;
#[cfg(feature = "sqlite")]
pub mod sqlite;
pub mod writer;

use std::path::Path;

use lar_plugin_api::{EntityId, State};

pub use writer::StoreHandle;

/// Why a store operation failed. Backends map their own errors to `Backend`, so this trait
/// doesn't depend on rusqlite or redb types.
#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    /// File-system trouble.
    #[error("store I/O error: {0}")]
    Io(#[from] std::io::Error),
    /// The database engine reported an error.
    #[error("store backend error: {0}")]
    Backend(String),
    /// The data on disk is not what we wrote.
    #[error("store is corrupt: {0}")]
    Corrupt(String),
    /// The store (or its writer thread) has been closed.
    #[error("store is closed")]
    Closed,
}

/// Synchronous on purpose: it only runs on the writer thread, never on the async runtime.
pub trait Store: Send + 'static {
    /// Every saved state, in no particular order.
    fn load_states(&mut self) -> Result<Vec<State>, StoreError>;
    /// Durable (fsync'd) when it returns: alarm state will live here in Phase 6.
    fn put_state(&mut self, state: &State) -> Result<(), StoreError>;
    /// Removes a state; removing a missing one is fine.
    fn delete_state(&mut self, id: &EntityId) -> Result<(), StoreError>;
    /// One value from the key/value table.
    fn get_kv(&mut self, key: &str) -> Result<Option<Vec<u8>>, StoreError>;
    /// Stores a value durably.
    fn put_kv(&mut self, key: &str, value: &[u8]) -> Result<(), StoreError>;
}

/// Which database engine to use.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Backend {
    /// SQLite in WAL mode.
    #[cfg(feature = "sqlite")]
    Sqlite,
    /// redb.
    #[cfg(feature = "redb")]
    Redb,
}

/// Opens (creating if needed) the store at `path`.
// With no backend feature, `Backend` has no variants and `path` goes unused.
#[cfg_attr(
    not(any(feature = "sqlite", feature = "redb")),
    allow(unused_variables)
)]
pub fn open(backend: Backend, path: &Path) -> Result<Box<dyn Store>, StoreError> {
    match backend {
        #[cfg(feature = "sqlite")]
        Backend::Sqlite => Ok(Box::new(sqlite::SqliteStore::open(path)?)),
        #[cfg(feature = "redb")]
        Backend::Redb => Ok(Box::new(redb::RedbStore::open(path)?)),
    }
}
