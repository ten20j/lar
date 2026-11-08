#![cfg(all(feature = "redb", feature = "conformance"))]

use lar_store::redb::RedbStore;

#[test]
fn conformance() {
    lar_store::conformance::run_all(&|p| Box::new(RedbStore::open(p).expect("open")));
}

#[test]
fn non_database_file_is_an_error_not_a_panic() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("not-a-db.redb");
    std::fs::write(
        &path,
        "this is plainly not a redb database, just some text\n".repeat(200),
    )
    .expect("write");
    match RedbStore::open(&path) {
        Ok(_) => panic!("opening a text file must fail"),
        Err(e) => {
            let msg = e.to_string();
            assert!(!msg.is_empty(), "error should have a message");
            assert!(
                matches!(e, lar_store::StoreError::Backend(_)),
                "unexpected variant: {msg}"
            );
        }
    }
}
