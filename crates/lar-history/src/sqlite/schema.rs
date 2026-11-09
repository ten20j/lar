//! `history.db`'s pragmas and tables (Phase 3 plan section 5.5, D29, D42).

use rusqlite::Connection;

use crate::HistoryError;

/// The schema version this build writes and reads (`PRAGMA user_version`).
pub const VERSION: i64 = 1;

/// D42: WAL, cheap syncs, a small cache, and a bounded WAL file.
const PRAGMAS: &str = "
PRAGMA journal_mode = WAL;
PRAGMA synchronous = NORMAL;
PRAGMA cache_size = -512;
PRAGMA journal_size_limit = 4194304;
PRAGMA busy_timeout = 5000;
";

/// Every table and index; safe to run on an existing file.
const TABLES: &str = "
CREATE TABLE IF NOT EXISTS series (
  id INTEGER PRIMARY KEY,
  entity_id TEXT NOT NULL, kind INTEGER NOT NULL, unit TEXT NOT NULL,
  first_ms INTEGER,
  last_ms INTEGER,
  UNIQUE (entity_id, kind, unit));
CREATE TABLE IF NOT EXISTS staging (
  id INTEGER PRIMARY KEY, series_id INTEGER NOT NULL, at_ms INTEGER NOT NULL, raw TEXT);
CREATE TABLE IF NOT EXISTS num_blocks (
  series_id INTEGER NOT NULL, hour INTEGER NOT NULL, count INTEGER NOT NULL, data BLOB NOT NULL,
  PRIMARY KEY (series_id, hour)) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS attributes (id INTEGER PRIMARY KEY, hash INTEGER NOT NULL, json TEXT NOT NULL);
CREATE INDEX IF NOT EXISTS attributes_hash ON attributes (hash);
CREATE TABLE IF NOT EXISTS text_states (
  series_id INTEGER NOT NULL, at_ms INTEGER NOT NULL, state TEXT NOT NULL, attrs_id INTEGER NOT NULL,
  PRIMARY KEY (series_id, at_ms)) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS stats_staging (
  id INTEGER PRIMARY KEY, series_id INTEGER NOT NULL, start_s INTEGER NOT NULL,
  mean REAL NOT NULL, min REAL NOT NULL, max REAL NOT NULL, secs REAL NOT NULL);
CREATE TABLE IF NOT EXISTS stats_5m (
  series_id INTEGER NOT NULL, start_s INTEGER NOT NULL,
  mean REAL NOT NULL, min REAL NOT NULL, max REAL NOT NULL, secs REAL NOT NULL,
  PRIMARY KEY (series_id, start_s)) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS stats_hour (
  series_id INTEGER NOT NULL, start_s INTEGER NOT NULL,
  mean REAL NOT NULL, min REAL NOT NULL, max REAL NOT NULL, secs REAL NOT NULL,
  imported INTEGER NOT NULL DEFAULT 0,
  PRIMARY KEY (series_id, start_s)) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS gaps (from_ms INTEGER NOT NULL, to_ms INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS size_log (day TEXT PRIMARY KEY, bytes INTEGER NOT NULL) WITHOUT ROWID;
";

/// Sets the pragmas, refuses a file with another `user_version`, creates the tables and stamps
/// a new file with [`VERSION`].
pub fn apply(conn: &Connection) -> Result<(), HistoryError> {
    conn.execute_batch(PRAGMAS)?;
    let version: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    if version != 0 && version != VERSION {
        return Err(HistoryError::Corrupt(format!(
            "unsupported schema version {version}"
        )));
    }
    conn.execute_batch(TABLES)?;
    if version == 0 {
        conn.pragma_update(None, "user_version", VERSION)?;
    }
    Ok(())
}
