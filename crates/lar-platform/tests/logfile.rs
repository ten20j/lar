//! Appending, size-based rotation, and line integrity across a rotation.

use std::io::Write;
use std::path::PathBuf;

use lar_platform::LogFile;
use tracing_subscriber::fmt::MakeWriter;

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("lar-logfile-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn rotated(path: &std::path::Path) -> PathBuf {
    let mut s = path.as_os_str().to_owned();
    s.push(".1");
    s.into()
}

#[test]
fn appends_to_an_existing_file() {
    let dir = temp_dir("append");
    let path = dir.join("lar.log");
    std::fs::write(&path, "old\n").unwrap();
    let log = LogFile::open(&path, 1000).unwrap();
    (&log).write_all(b"new\n").unwrap();
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "old\nnew\n");
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn rotates_to_dot_one_at_the_limit_and_replaces_the_old_one() {
    let dir = temp_dir("rotate");
    let path = dir.join("lar.log");
    let log = LogFile::open(&path, 100).unwrap();
    let line = format!("{}\n", "x".repeat(29)); // 30 bytes
    for _ in 0..4 {
        (&log).write_all(line.as_bytes()).unwrap();
    }
    // 120 bytes written, none rotated yet: the check runs before each write and 90 < 100.
    assert!(!rotated(&path).exists());
    (&log).write_all(b"first-after\n").unwrap();
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "first-after\n");
    assert_eq!(std::fs::read_to_string(rotated(&path)).unwrap().len(), 120);

    // A second rotation replaces `.1`.
    while std::fs::metadata(&path).unwrap().len() < 100 {
        (&log).write_all(line.as_bytes()).unwrap();
    }
    (&log).write_all(b"second-after\n").unwrap();
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "second-after\n");
    assert!(
        std::fs::read_to_string(rotated(&path))
            .unwrap()
            .starts_with("first-after\n")
    );
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn open_counts_the_existing_size_toward_the_limit() {
    let dir = temp_dir("existing");
    let path = dir.join("lar.log");
    std::fs::write(&path, "y".repeat(50)).unwrap();
    let log = LogFile::open(&path, 50).unwrap();
    (&log).write_all(b"fresh\n").unwrap();
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "fresh\n");
    assert_eq!(
        std::fs::read_to_string(rotated(&path)).unwrap(),
        "y".repeat(50)
    );
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn no_partial_lines_across_a_rotation() {
    let dir = temp_dir("partial");
    let path = dir.join("lar.log");
    let log = LogFile::open(&path, 40).unwrap();
    // Lines arrive in odd fragments, as a formatter might write them.
    let mut w = log.make_writer();
    for i in 0..30 {
        let line = format!("line-{i:03}-abcdefghij\n");
        let (a, b) = line.as_bytes().split_at(7);
        w.write_all(a).unwrap();
        w.write_all(b).unwrap();
    }
    w.flush().unwrap();
    drop(log);

    let mut all = std::fs::read_to_string(rotated(&path)).unwrap();
    all.push_str(&std::fs::read_to_string(&path).unwrap());
    for file in [&path, &rotated(&path)] {
        let text = std::fs::read_to_string(file).unwrap();
        assert!(
            text.is_empty() || text.ends_with('\n'),
            "{file:?} ends mid-line"
        );
        for l in text.lines() {
            assert!(
                l.starts_with("line-") && l.ends_with("abcdefghij"),
                "bad line {l:?}"
            );
        }
    }
    // Only the newest two files are kept, so older lines are gone, but the newest line is there.
    assert!(all.contains("line-029-abcdefghij\n"));
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn an_unfinished_line_is_held_until_flush() {
    let dir = temp_dir("hold");
    let path = dir.join("lar.log");
    let log = LogFile::open(&path, 1000).unwrap();
    (&log).write_all(b"half").unwrap();
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "");
    (&log).write_all(b" line\nnext").unwrap();
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "half line\n");
    (&log).flush().unwrap();
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "half line\nnext");
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn creates_missing_directories_and_serves_as_a_make_writer() {
    let dir = temp_dir("mkwriter");
    let path = dir.join("nested/lar.log");
    let log = LogFile::open(&path, 10_000).unwrap();
    writeln!(log.make_writer(), "hello from lar").unwrap();
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "hello from lar\n");
    std::fs::remove_dir_all(dir).unwrap();
}
