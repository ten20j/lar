//! SQLite backend: WAL mode, `synchronous=FULL`, each write its own transaction.
//!
//! `fullfsync` matters on macOS, where plain `fsync` leaves data in the drive's cache: without
//! it, `synchronous=FULL` isn't power-loss safe on the Mac mini. SQLite ignores it elsewhere.

use std::path::Path;

use lar_plugin_api::{EntityId, State};
use rusqlite::{Connection, OptionalExtension, params};

use crate::{Store, StoreError};

/// The schema version stored in `PRAGMA user_version`.
const SCHEMA_VERSION: i64 = 1;

/// SQLite in WAL mode with `synchronous=FULL`.
pub struct SqliteStore {
    conn: Connection,
}

fn backend(e: rusqlite::Error) -> StoreError {
    StoreError::Backend(e.to_string())
}

impl SqliteStore {
    /// Opens or creates the database at `path`.
    pub fn open(path: &Path) -> Result<Self, StoreError> {
        let conn = Connection::open(path).map_err(backend)?;
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = FULL;
             PRAGMA fullfsync = ON;
             PRAGMA busy_timeout = 5000;
             CREATE TABLE IF NOT EXISTS states (
                 entity_id TEXT PRIMARY KEY,
                 json TEXT NOT NULL
             );
             CREATE TABLE IF NOT EXISTS kv (
                 key TEXT PRIMARY KEY,
                 value BLOB NOT NULL
             );",
        )
        .map_err(backend)?;
        let version: i64 = conn
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .map_err(backend)?;
        if version == 0 {
            conn.execute_batch(&format!("PRAGMA user_version = {SCHEMA_VERSION};"))
                .map_err(backend)?;
        } else if version != SCHEMA_VERSION {
            return Err(StoreError::Corrupt(format!(
                "unsupported schema version {version}"
            )));
        }
        Ok(Self { conn })
    }
}

impl Store for SqliteStore {
    fn load_states(&mut self) -> Result<Vec<State>, StoreError> {
        let mut stmt = self
            .conn
            .prepare("SELECT entity_id, json FROM states")
            .map_err(backend)?;
        let rows = stmt
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
            .map_err(backend)?;
        let mut out = Vec::new();
        for row in rows {
            let (id, json) = row.map_err(backend)?;
            let state: State = serde_json::from_str(&json)
                .map_err(|e| StoreError::Corrupt(format!("state {id}: {e}")))?;
            out.push(state);
        }
        Ok(out)
    }

    fn put_state(&mut self, state: &State) -> Result<(), StoreError> {
        let json = serde_json::to_string(state)
            .map_err(|e| StoreError::Backend(format!("encode state: {e}")))?;
        self.conn
            .prepare("INSERT OR REPLACE INTO states (entity_id, json) VALUES (?1, ?2)")
            .map_err(backend)?
            .execute(params![state.entity_id.to_string(), json])
            .map_err(backend)?;
        Ok(())
    }

    fn delete_state(&mut self, id: &EntityId) -> Result<(), StoreError> {
        self.conn
            .prepare("DELETE FROM states WHERE entity_id = ?1")
            .map_err(backend)?
            .execute(params![id.to_string()])
            .map_err(backend)?;
        Ok(())
    }

    fn get_kv(&mut self, key: &str) -> Result<Option<Vec<u8>>, StoreError> {
        self.conn
            .prepare("SELECT value FROM kv WHERE key = ?1")
            .map_err(backend)?
            .query_row(params![key], |r| r.get::<_, Vec<u8>>(0))
            .optional()
            .map_err(backend)
    }

    fn put_kv(&mut self, key: &str, value: &[u8]) -> Result<(), StoreError> {
        self.conn
            .prepare("INSERT OR REPLACE INTO kv (key, value) VALUES (?1, ?2)")
            .map_err(backend)?
            .execute(params![key, value])
            .map_err(backend)?;
        Ok(())
    }
}
