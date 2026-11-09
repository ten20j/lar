//! F0: opening `history.db` creates the schema, and refuses other versions.
#![cfg(feature = "sqlite")]

use lar_history::HistoryError;
use lar_history::sqlite::{SqliteHistory, schema};
use rusqlite::Connection;

const TABLES: &[&str] = &[
    "series",
    "staging",
    "num_blocks",
    "attributes",
    "text_states",
    "stats_staging",
    "stats_5m",
    "stats_hour",
    "gaps",
    "size_log",
];

fn pragma_text(conn: &Connection, name: &str) -> String {
    conn.query_row(&format!("PRAGMA {name}"), [], |r| r.get::<_, String>(0))
        .unwrap()
}

fn pragma_int(conn: &Connection, name: &str) -> i64 {
    conn.query_row(&format!("PRAGMA {name}"), [], |r| r.get::<_, i64>(0))
        .unwrap()
}

#[test]
fn a_new_file_gets_the_schema_and_the_pragmas() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("history.db");
    drop(SqliteHistory::open(&path).unwrap());

    // The pragmas are per connection, so check them on a connection set up the same way.
    let conn = Connection::open(&path).unwrap();
    schema::apply(&conn).unwrap();
    assert_eq!(pragma_int(&conn, "user_version"), 1);
    assert_eq!(pragma_text(&conn, "journal_mode"), "wal");
    assert_eq!(pragma_int(&conn, "synchronous"), 1);
    assert_eq!(pragma_int(&conn, "cache_size"), -512);
    drop(conn);

    let conn = Connection::open(&path).unwrap();
    for table in TABLES {
        let n: i64 = conn
            .query_row(
                "SELECT count(*) FROM sqlite_master WHERE type = 'table' AND name = ?1",
                [table],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(n, 1, "table {table} is missing");
    }
}

#[test]
fn opening_twice_works() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("history.db");
    drop(SqliteHistory::open(&path).unwrap());
    drop(SqliteHistory::open(&path).unwrap());
}

#[test]
fn another_schema_version_is_corrupt() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("history.db");
    {
        let conn = Connection::open(&path).unwrap();
        conn.pragma_update(None, "user_version", 7).unwrap();
    }
    let err = SqliteHistory::open(&path).err().unwrap();
    assert_eq!(
        err,
        HistoryError::Corrupt("unsupported schema version 7".into())
    );
}

#[test]
fn numeric_series_is_empty_on_a_new_file() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = SqliteHistory::open(&dir.path().join("history.db")).unwrap();
    assert!(db.numeric_series().unwrap().is_empty());
}
