#![cfg(all(feature = "sqlite", feature = "conformance"))]

use lar_store::sqlite::SqliteStore;

#[test]
fn conformance() {
    lar_store::conformance::run_all(&|p| Box::new(SqliteStore::open(p).expect("open")));
}
